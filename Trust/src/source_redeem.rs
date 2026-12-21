//! The "🎛 Set OBS Source" redeem type: a redeem that sets a source of OBS:
//! shown, hidden or toggled (with a transition, item_fx.rs), its volume when
//! it has audio, and its filters: on, off or toggled, and any of their
//! settings. It sets what was chosen and leaves the rest alone. With a timer,
//! what it changed then goes back as it was.
//!
//! While a transition shows or hides the source, its filters' numbers glide to
//! their new values with it (as in a pose's move); the rest is set at once.
//!
//! The redeem keeps it as its `obsSource` setting. OBS is only changed on its
//! UI thread.

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::obs_source::{self, SourceFilterInfo, trust_log};

/// The redeem's `type`
pub const TYPE: &str = "obs-source";
pub const LABEL: &str = "🎛 Set OBS Source";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SourceSetting {
    pub source: String,
    /// The scene it's shown or hidden in; "": the one showing
    pub scene: String,
    /// "show", "hide" or "toggle"; "": left as it is
    pub visible: String,
    /// As item_fx::set_visibility takes it ("obs:fade_transition", "theater:pop"); "": none
    pub transition: String,
    pub transition_ms: u32,
    /// OBS's (1 = 0 dB); none: left as it is
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f32>,
    /// By the filter's name
    pub filters: BTreeMap<String, FilterSetting>,
    /// Seconds, then back as it was; 0: it stays
    pub timer: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FilterSetting {
    /// "on", "off" or "toggle"; "": left as it is
    pub enabled: String,
    /// Only the ones to set
    pub settings: Map<String, Value>,
}

/// One thing to set on a source
#[derive(Clone, Debug, PartialEq)]
enum Change {
    Visible { scene: String, action: String, transition: String, ms: u32 },
    Volume(f32),
    Enabled { filter: String, action: String },
    Setting { filter: String, key: String, value: Value },
}

impl Change {
    /// What it sets, whatever the value
    fn what(&self) -> String {
        match self {
            Change::Visible { scene, .. } => format!("visible\n{scene}"),
            Change::Volume(_) => "volume".into(),
            Change::Enabled { filter, .. } => format!("enabled\n{filter}"),
            Change::Setting { filter, key, .. } => format!("setting\n{filter}\n{key}"),
        }
    }
}

/// What `setting` asks for, `scene` being the one showing
fn changes(setting: &SourceSetting, scene: &str) -> Vec<Change> {
    let mut out = Vec::new();
    // Filters and volume first: a source appears as it's meant to be
    for (filter, f) in &setting.filters {
        for (key, value) in &f.settings {
            out.push(Change::Setting { filter: filter.clone(), key: key.clone(), value: value.clone() });
        }
        if !f.enabled.is_empty() {
            out.push(Change::Enabled { filter: filter.clone(), action: f.enabled.clone() });
        }
    }
    if let Some(volume) = setting.volume {
        out.push(Change::Volume(volume));
    }
    if !setting.visible.is_empty() {
        out.push(Change::Visible {
            scene: if setting.scene.is_empty() { scene.to_string() } else { setting.scene.clone() },
            action: setting.visible.clone(),
            transition: setting.transition.clone(),
            ms: setting.transition_ms,
        });
    }
    out
}

// ─── Timers ─────────────────────────────────────────────────────────────────

/// Changes on a timer: (source, what) → how it was, and the firing it waits for
type Waiting = HashMap<(String, String), (Change, u64)>;
static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);
static FIRINGS: AtomicU64 = AtomicU64::new(0);

/// The last firing to set each thing, (source, what): an older one still
/// gliding there lets go of it
static OWNERS: Mutex<BTreeMap<(String, String), u64>> = Mutex::new(BTreeMap::new());

/// Runs `f` on OBS's UI thread in `wait`
pub(crate) fn later(wait: Duration, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("source-redeem".into()).spawn(move || {
        std::thread::sleep(wait);
        on_ui_thread(f);
    });
}

/// Notes that `source` is changed from `before`: fired again while a timer
/// runs, the timer starts over and it still goes back as it was before the
/// first; without a timer (`firing`: None), it stays.
fn note(waiting: &mut Waiting, source: &str, before: Change, changed: bool, firing: Option<u64>) {
    let key = (source.to_string(), before.what());
    match (firing, waiting.get_mut(&key)) {
        (Some(firing), Some(old)) => old.1 = firing,
        (Some(firing), None) if changed => {
            waiting.insert(key, (before, firing));
        }
        (None, _) => {
            waiting.remove(&key);
        }
        _ => {}
    }
}

/// What the timer of `firing` puts back
fn due(waiting: &mut Waiting, firing: u64) -> Vec<(String, Change)> {
    let keys: Vec<_> = waiting.iter().filter(|(_, (_, f))| *f == firing).map(|(k, _)| k.clone()).collect();
    keys.into_iter().filter_map(|k| waiting.remove(&k).map(|(before, _)| (k.0, before))).collect()
}

// ─── Setting it (OBS's UI thread) ───────────────────────────────────────────

/// Runs `f` on OBS's UI thread, soon; false when OBS isn't there
fn on_ui_thread(f: impl FnOnce() + Send + 'static) -> bool {
    type Task = Box<dyn FnOnce() + Send>;
    unsafe extern "C" fn run(param: *mut c_void) {
        let task = *unsafe { Box::from_raw(param as *mut Task) };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(task)).is_err() {
            trust_log("[Set OBS source] ⚠️ it panicked");
        }
    }
    let param = Box::into_raw(Box::new(Box::new(f) as Task)) as *mut c_void;
    let queued = obs_source::queue_ui_task(run, param);
    if !queued {
        drop(unsafe { Box::from_raw(param as *mut Task) });
    }
    queued
}

/// `source` as it is now, for what `change` sets, and whether that changes it
fn before(source: &str, change: &Change, filters: &[SourceFilterInfo]) -> Result<(Change, bool), String> {
    let find = |name: &str| filters.iter().find(|f| f.name == name).ok_or(format!("no filter \"{name}\""));
    Ok(match change {
        Change::Visible { scene, action, transition, ms } => {
            let now = crate::item_fx::is_visible(scene, source)?;
            let was = Change::Visible { scene: scene.clone(), action: if now { "show" } else { "hide" }.into(), transition: transition.clone(), ms: *ms };
            (was, action == "toggle" || (action == "show") != now)
        }
        Change::Volume(volume) => {
            let now = obs_source::query_source_volume(source).ok_or("it has no volume")?;
            (Change::Volume(now), (now - volume).abs() > 1e-4)
        }
        Change::Enabled { filter, action } => {
            let now = find(filter)?.enabled;
            (Change::Enabled { filter: filter.clone(), action: if now { "on" } else { "off" }.into() }, action == "toggle" || (action == "on") != now)
        }
        Change::Setting { filter, key, value } => {
            let now = find(filter)?.settings.get(key).cloned().ok_or(format!("no setting \"{key}\" in \"{filter}\""))?;
            let same = now == *value;
            (Change::Setting { filter: filter.clone(), key: key.clone(), value: now }, !same)
        }
    })
}

/// Sets `changes` on `source`; what couldn't be
fn set(source: &str, changes: &[Change], filters: &[SourceFilterInfo]) -> Vec<String> {
    let mut problems = Vec::new();
    // Each filter's settings together: one update
    let mut settings: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
    for change in changes {
        if let Change::Setting { filter, key, value } = change {
            settings.entry(filter).or_default().insert(key.clone(), value.clone());
        }
    }
    for (filter, map) in settings {
        let done = filters.iter().find(|f| f.name == filter).is_some_and(|f| crate::studio_app::write_filter_settings(source, f, map));
        if !done {
            problems.push(format!("the settings of \"{filter}\" weren't taken"));
        }
    }
    for change in changes {
        match change {
            Change::Setting { .. } => {}
            Change::Enabled { filter, action } => {
                let now = filters.iter().find(|f| f.name == *filter).is_some_and(|f| f.enabled);
                let on = if action == "toggle" { !now } else { action == "on" };
                if !obs_source::set_source_filter_enabled(source, filter, on) {
                    problems.push(format!("no filter \"{filter}\""));
                }
            }
            Change::Volume(volume) => {
                if !obs_source::set_source_volume(source, *volume) {
                    problems.push("its volume wasn't set".into());
                }
            }
            Change::Visible { scene, action, transition, ms } => {
                if let Err(e) = crate::item_fx::set_visibility(scene, source, action, transition, *ms, "") {
                    problems.push(e);
                }
            }
        }
    }
    problems
}

/// How long the transition among `changes` will play on `source`, if one will
fn transition_time(source: &str, changes: &[Change]) -> Option<Duration> {
    changes.iter().find_map(|c| match c {
        Change::Visible { scene, action, transition, ms } if !transition.is_empty() && *ms > 0 => {
            let now = crate::item_fx::is_visible(scene, source).ok()?;
            (action == "toggle" || (action == "show") != now).then(|| Duration::from_millis(*ms as u64))
        }
        _ => None,
    })
}

/// A setting that's an amount: a choice or a colour has numbers too, but
/// nothing between two of them
fn is_amount(props: &[crate::filter_props::Prop], key: &str) -> bool {
    use crate::filter_props::Kind;
    props.iter().any(|p| match &p.kind {
        Kind::Int { .. } | Kind::Float { .. } => p.name == key,
        Kind::Group { children, .. } => is_amount(children, key),
        _ => false,
    })
}

/// Sets `changes` on `source`, for firing `id`: filters' amounts along the
/// transition when there's one, the rest now. What couldn't be
fn apply(source: &str, changes: Vec<Change>, filters: &[SourceFilterInfo], id: u64) -> Vec<String> {
    {
        let mut owners = OWNERS.lock();
        for change in &changes {
            owners.insert((source.to_string(), change.what()), id);
        }
    }
    let time = transition_time(source, &changes);
    let mut props: HashMap<String, Vec<crate::filter_props::Prop>> = HashMap::new();
    let (gliding, now): (Vec<Change>, Vec<Change>) = changes.into_iter().partition(|c| match c {
        Change::Setting { filter, key, .. } if time.is_some() => {
            let props = props.entry(filter.clone()).or_insert_with(|| crate::filter_props::query(source, filter).unwrap_or_default());
            is_amount(props, key)
        }
        _ => false,
    });
    let problems = set(source, &now, filters);
    if let Some(time) = time.filter(|_| !gliding.is_empty()) {
        glide(source.to_string(), gliding, filters.to_vec(), time, id);
    }
    problems
}

/// Moves filters' settings from what `filters` has to `changes` over `time`
fn glide(source: String, changes: Vec<Change>, filters: Vec<SourceFilterInfo>, time: Duration, id: u64) {
    let all = std::sync::Arc::new((source, changes, filters));
    let _ = std::thread::Builder::new().name("source-redeem-glide".into()).spawn(move || {
        let start = Instant::now();
        loop {
            let progress = (start.elapsed().as_secs_f32() / time.as_secs_f32()).min(1.0);
            let step = all.clone();
            on_ui_thread(move || {
                let (source, changes, filters) = &*step;
                for filter in filters {
                    let mut target = Map::new();
                    for change in changes {
                        if let Change::Setting { filter: name, key, value } = change
                            && *name == filter.name
                            && OWNERS.lock().get(&(source.clone(), change.what())) == Some(&id)
                        {
                            target.insert(key.clone(), value.clone());
                        }
                    }
                    let writes = crate::studio_app::filter_settings_step(&filter.id, filter.settings.as_object(), &target, progress);
                    if !writes.is_empty() {
                        crate::studio_app::write_filter_settings(source, filter, writes);
                    }
                }
            });
            if progress >= 1.0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(33));
        }
    });
}

fn say_problems(name: &str, source: &str, problems: &[String]) {
    if !problems.is_empty() {
        let msg = format!("⚠️ {name}, on \"{source}\": {}", problems.join("; "));
        trust_log(&format!("[Set OBS source] {msg}"));
        crate::studio_app::show_trigger_status(msg);
    }
}

fn run(name: &str, setting: &SourceSetting) {
    let source = setting.source.trim();
    let scene = obs_source::current_obs_scene_name().unwrap_or_default();
    let filters = crate::studio_app::studio_filter_list(source);
    let id = FIRINGS.fetch_add(1, Ordering::Relaxed) + 1;
    let firing = (setting.timer > 0.0).then_some(id);

    // What can be is set, even when something else of it isn't there
    let (mut doable, mut problems) = (Vec::new(), Vec::new());
    for change in changes(setting, &scene) {
        match before(source, &change, &filters) {
            Ok((was, changed)) => {
                note(WAITING.lock().get_or_insert_default(), source, was, changed, firing);
                doable.push(change);
            }
            Err(e) => problems.push(e),
        }
    }
    if doable.is_empty() {
        say_problems(name, source, &problems);
        return;
    }
    let count = doable.len();
    problems.extend(apply(source, doable, &filters, id));
    say_problems(name, source, &problems);
    let back = if firing.is_some() { format!(", back in {} s", setting.timer) } else { String::new() };
    trust_log(&format!("[Set OBS source] 🎛 {name}: {} thing(s) set on \"{source}\"{back}", count));

    let Some(firing) = firing else { return };
    let (name, wait) = (name.to_string(), Duration::from_secs_f64(setting.timer.clamp(0.05, 86_400.0)));
    later(wait, move || {
        let mut sources: BTreeMap<String, Vec<Change>> = BTreeMap::new();
        for (source, change) in due(WAITING.lock().get_or_insert_default(), firing) {
            sources.entry(source).or_default().push(change);
        }
        for (source, changes) in sources {
            let filters = crate::studio_app::studio_filter_list(&source);
            let id = FIRINGS.fetch_add(1, Ordering::Relaxed) + 1;
            say_problems(&name, &source, &apply(&source, changes, &filters, id));
            trust_log(&format!("[Set OBS source] ↩ {name}: \"{source}\" back as it was"));
        }
    });
}

/// Fires a redeem of this type (its settings `val`); false when there's
/// nothing to set, or no OBS
pub fn fire(val: &Value) -> bool {
    let name = val.get("name").and_then(|n| n.as_str()).unwrap_or("Set OBS source").to_string();
    let setting: SourceSetting = val.get("obsSource").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let why = if setting.source.trim().is_empty() {
        "no source picked"
    } else if changes(&setting, "").is_empty() {
        "nothing to set"
    } else {
        let redeem = name.clone();
        if on_ui_thread(move || run(&redeem, &setting)) {
            return true;
        }
        "OBS isn't there"
    };
    trust_log(&format!("[Set OBS source] ⚠️ {name}: {why}"));
    false
}

// ─── The Studio's form ──────────────────────────────────────────────────────

/// OBS's sources, read on its UI thread every few seconds while the form shows
static SOURCES: Mutex<(Vec<String>, Option<Instant>)> = Mutex::new((Vec::new(), None));
static READING: AtomicBool = AtomicBool::new(false);

fn source_names() -> Vec<String> {
    let (names, at) = SOURCES.lock().clone();
    if at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) && !READING.swap(true, Ordering::SeqCst) {
        let queued = on_ui_thread(|| {
            let mut names = crate::script_filters::all_source_names();
            names.sort_by_key(|n| n.to_lowercase());
            *SOURCES.lock() = (names, Some(Instant::now()));
            READING.store(false, Ordering::SeqCst);
        });
        if !queued {
            READING.store(false, Ordering::SeqCst);
        }
    }
    names
}

/// The picked source as it is now: its values every half second, its filters'
/// controls every five (as the Studio's own filter list)
#[derive(Default, Clone)]
struct Seen {
    source: String,
    at: Option<Instant>,
    props_at: Option<Instant>,
    filters: Vec<SourceFilterInfo>,
    props: HashMap<String, Option<Vec<crate::filter_props::Prop>>>,
    volume: Option<f32>,
}
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

fn seen(source: &str) -> Seen {
    let mut kept = SEEN.lock();
    let seen = kept.get_or_insert_default();
    if seen.source != source {
        *seen = Seen { source: source.into(), ..Default::default() };
    }
    let old = |t: Option<Instant>, ms: u64| t.is_none_or(|t| t.elapsed() > Duration::from_millis(ms));
    if !source.is_empty() && old(seen.at, 500) {
        seen.at = Some(Instant::now());
        seen.filters = crate::studio_app::studio_filter_list(source);
        // (Theater Scene's own, not for a redeem to touch)
        seen.filters.retain(|f| f.id != "theater_render_gate");
        seen.volume = obs_source::query_source_volume(source);
        let known = seen.filters.len() == seen.props.len() && seen.filters.iter().all(|f| seen.props.contains_key(&f.name));
        if !known || old(seen.props_at, 5000) {
            seen.props_at = Some(Instant::now());
            seen.props = seen.filters.iter().map(|f| (f.name.clone(), crate::filter_props::query(source, &f.name))).collect();
        }
    }
    seen.clone()
}

/// A choice among (value, label) pairs; true when it changed
fn choice(ui: &mut egui::Ui, id: impl std::hash::Hash, label: &str, value: &mut String, options: &[(String, String)]) -> bool {
    let shown = options.iter().find(|(v, _)| v == value).map(|(_, l)| l.clone()).unwrap_or_else(|| value.clone());
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(("source_redeem", id)).selected_text(shown).height(360.0).show_ui(ui, |ui| {
            for (v, l) in options {
                if ui.selectable_label(value == v, l).clicked() && value != v {
                    *value = v.clone();
                    changed = true;
                }
            }
        });
    });
    changed
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect()
}

/// A setting's name as its filter shows it
fn prop_label(props: &[crate::filter_props::Prop], key: &str) -> Option<String> {
    props.iter().find_map(|p| {
        if p.name == key {
            return Some(p.label.clone());
        }
        match &p.kind {
            crate::filter_props::Kind::Group { children, .. } => prop_label(children, key),
            _ => None,
        }
    })
}

fn quiet(text: &str) -> egui::RichText {
    egui::RichText::new(text).small().color(egui::Color32::from_rgb(148, 163, 184))
}

/// The redeem's settings; true when they changed
pub fn editor_ui(ui: &mut egui::Ui, setting: &mut Option<SourceSetting>) -> bool {
    let mut changed = false;
    let s = setting.get_or_insert_with(|| {
        changed = true;
        SourceSetting { transition_ms: 300, ..Default::default() }
    });
    ui.ctx().request_repaint_after(Duration::from_millis(500));
    let scenes = crate::state::get_state().studio_available_scenes.read().clone();

    // The source: those of OBS, then its scenes (one inside another, or its filters)
    let mut sources: Vec<(String, String)> = source_names().into_iter().map(|n| (n.clone(), n)).collect();
    sources.extend(scenes.iter().map(|n| (n.clone(), format!("🎬 {n}"))));
    if s.source.is_empty() {
        sources.insert(0, (String::new(), "Pick a source".into()));
    }
    let old = s.source.clone();
    if choice(ui, "source", "Source:", &mut s.source, &sources) {
        changed = true;
        if !old.is_empty() {
            // The other source's filters and volume aren't this one's
            s.filters.clear();
            s.volume = None;
        }
    }
    if s.source.is_empty() {
        return changed;
    }
    let now = seen(&s.source);
    ui.label(quiet("It sets what you choose here, and leaves the rest of the source alone."));
    ui.add_space(4.0);

    changed |= choice(ui, "visible", "👁 Visibility:", &mut s.visible, &pairs(&[("", "Leave it as it is"), ("show", "Show"), ("hide", "Hide"), ("toggle", "Toggle")]));
    if !s.visible.is_empty() {
        ui.indent("source_redeem_visible", |ui| {
            let mut list = pairs(&[("", "The one showing")]);
            list.extend(scenes.iter().map(|n| (n.clone(), n.clone())));
            changed |= choice(ui, "scene", "In scene:", &mut s.scene, &list);
            static TRANSITIONS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
            let mut list = TRANSITIONS.lock();
            if list.is_empty() {
                let text = |v: &Value, k: &str| v.get(k).and_then(|t| t.as_str()).unwrap_or("").to_string();
                *list = pairs(&[("", "None")]);
                list.extend(crate::item_fx::transitions_json().iter().map(|t| (text(t, "id"), text(t, "name"))).filter(|(id, _)| id != "obs:cut_transition"));
            }
            changed |= choice(ui, "transition", "Transition:", &mut s.transition, &list);
            if !s.transition.is_empty() {
                changed |= ui.add(egui::Slider::new(&mut s.transition_ms, 50..=5000).step_by(50.0).suffix(" ms").text("Duration").clamping(egui::SliderClamping::Edits)).changed();
            }
        });
    }

    // Its volume, when it has one (or the redeem sets one already)
    if now.volume.is_some() || s.volume.is_some() {
        ui.horizontal(|ui| {
            let mut on = s.volume.is_some();
            if ui.checkbox(&mut on, "🔊 Volume").changed() {
                s.volume = on.then(|| now.volume.unwrap_or(1.0));
                changed = true;
            }
            if let Some(volume) = s.volume {
                let mut db = crate::studio_app::volume_to_db(volume);
                let max = db.max(0.0);
                if ui.add(crate::studio_app::volume_slider(&mut db, max)).changed() {
                    s.volume = Some(crate::studio_app::db_to_volume(db));
                    changed = true;
                }
            }
            if now.volume.is_none() {
                ui.label(quiet("this source has no audio now"));
            }
        });
    }

    if !now.filters.is_empty() || !s.filters.is_empty() {
        ui.add_space(4.0);
        ui.label(egui::RichText::new("🎨 Filters").strong());
        ui.label(quiet("Change a setting to have the redeem set it: nothing moves in OBS until it fires."));
    }
    let mut names: Vec<String> = now.filters.iter().map(|f| f.name.clone()).collect();
    names.extend(s.filters.keys().filter(|n| !now.filters.iter().any(|f| f.name == **n)).cloned());
    for name in names {
        let live = now.filters.iter().find(|f| f.name == name);
        let mut f = s.filters.get(&name).cloned().unwrap_or_default();
        let set = f != FilterSetting::default();
        let title = if set {
            egui::RichText::new(format!("✔ {name}")).strong().color(egui::Color32::from_rgb(134, 239, 172))
        } else {
            egui::RichText::new(name.clone())
        };
        egui::CollapsingHeader::new(title).id_salt(("source_redeem_filter", &name)).default_open(set).show(ui, |ui| {
            if live.is_none() {
                ui.label(egui::RichText::new("The source hasn't this filter now.").small().color(egui::Color32::from_rgb(234, 179, 8)));
            }
            choice(ui, ("enabled", &name), "The filter:", &mut f.enabled, &pairs(&[("", "Leave it as it is"), ("on", "On"), ("off", "Off"), ("toggle", "Toggle")]));

            let props = now.props.get(&name).cloned().flatten().unwrap_or_default();
            // What the redeem sets, each taken off with ✖
            let mut off = None;
            ui.horizontal_wrapped(|ui| {
                if !f.settings.is_empty() {
                    ui.label("Sets:");
                }
                for key in f.settings.keys() {
                    let label = prop_label(&props, key).unwrap_or_else(|| crate::studio_app::filter_setting_label(key).trim_end_matches(':').to_string());
                    if ui.small_button(format!("{label} ✖")).on_hover_text("Leave this one as it is").clicked() {
                        off = Some(key.clone());
                    }
                }
            });
            if let Some(key) = off {
                f.settings.remove(&key);
            }

            // Its controls, at the redeem's values, else as they are now
            let Some(live) = live else { return };
            let mut values = live.settings.clone();
            if let Some(map) = values.as_object_mut() {
                map.extend(f.settings.clone());
            }
            let edited = if props.is_empty() {
                let mut edited = None;
                for (key, value) in values.as_object().into_iter().flatten().filter(|(k, _)| *k != "debug") {
                    ui.horizontal(|ui| {
                        ui.label(crate::studio_app::filter_setting_label(key));
                        if let Some(v) = crate::studio_app::filter_setting_widget(ui, key, value) {
                            edited = Some((key.clone(), v));
                        }
                    });
                }
                edited
            } else {
                crate::studio_app::filter_props_ui(ui, &name, &props, &values)
            };
            if let Some((key, value)) = edited {
                f.settings.insert(key, value);
            }
        });
        if s.filters.get(&name).cloned().unwrap_or_default() != f {
            changed = true;
            if f == FilterSetting::default() {
                s.filters.remove(&name);
            } else {
                s.filters.insert(name, f);
            }
        }
    }

    ui.add_space(4.0);
    changed |= ui.add(egui::Slider::new(&mut s.timer, 0.0..=600.0).suffix(" s").text("⏱ Timer (then back as it was; 0 = it stays)").clamping(egui::SliderClamping::Edits)).changed();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn setting(v: Value) -> SourceSetting {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn it_sets_what_was_chosen_and_nothing_else() {
        assert_eq!(changes(&setting(json!({ "source": "Cam" })), "Live"), []);
        let s = setting(json!({
            "source": "Cam", "visible": "toggle", "volume": 0.5,
            "filters": { "Blur": { "enabled": "on", "settings": { "radius": 4 } }, "Key": {} }
        }));
        assert_eq!(changes(&s, "Live"), [
            Change::Setting { filter: "Blur".into(), key: "radius".into(), value: json!(4) },
            Change::Enabled { filter: "Blur".into(), action: "on".into() },
            Change::Volume(0.5),
            Change::Visible { scene: "Live".into(), action: "toggle".into(), transition: "".into(), ms: 0 },
        ]);
        // Its own scene, whichever is showing
        let s = setting(json!({ "source": "Cam", "scene": "Room", "visible": "hide" }));
        assert!(matches!(&changes(&s, "Live")[..], [Change::Visible { scene, .. }] if scene == "Room"));
    }

    #[test]
    fn fired_again_the_timer_starts_over_and_it_goes_back_as_it_was_first() {
        let mut w = Waiting::new();
        note(&mut w, "Cam", Change::Volume(1.0), true, Some(1));
        // Again before it's back: from 0.2 now, still back to 1.0, later
        note(&mut w, "Cam", Change::Volume(0.2), false, Some(2));
        assert_eq!(due(&mut w, 1), []);
        assert_eq!(due(&mut w, 2), [("Cam".to_string(), Change::Volume(1.0))]);
        assert!(w.is_empty());
        // Already so: nothing to put back
        note(&mut w, "Cam", Change::Volume(0.2), false, Some(3));
        assert_eq!(due(&mut w, 3), []);
        // Set for good meanwhile: it stays
        note(&mut w, "Cam", Change::Volume(1.0), true, Some(4));
        note(&mut w, "Mic", Change::Volume(1.0), true, Some(4));
        note(&mut w, "Cam", Change::Volume(0.2), true, None);
        assert_eq!(due(&mut w, 4), [("Mic".to_string(), Change::Volume(1.0))]);
    }

    #[test]
    fn only_amounts_glide() {
        use crate::filter_props::{Kind, ListFormat, Prop};
        let prop = |name: &str, kind| Prop { name: name.into(), label: name.into(), enabled: true, kind };
        let props = [
            prop("zoom", Kind::Float { min: 0.0, max: 10.0, step: 0.1, slider: true }),
            prop("camera", Kind::List { format: ListFormat::Int, items: Vec::new() }),
            prop("color", Kind::Color { alpha: false }),
            prop("more", Kind::Group { checkable: false, children: vec![prop("left", Kind::Int { min: 0, max: 9, step: 1, slider: false })] }),
        ];
        assert_eq!(["zoom", "camera", "color", "more", "left", "gone"].map(|k| is_amount(&props, k)), [true, false, false, false, true, false]);
    }

    #[test]
    fn the_redeem_keeps_it_and_fires_without_a_target() {
        let json = json!({ "name": "Cam off", "type": TYPE, "obsSource": { "source": "Cam", "visible": "hide", "transition": "theater:pop", "transitionMs": 400, "timer": 5.0 } });
        let config: crate::studio_app::RedeemConfig = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(config.obs_source.as_ref().unwrap().transition_ms, 400);
        assert_eq!(serde_json::to_value(&config).unwrap()["obsSource"]["visible"], "hide");
        // (No OBS in the tests; and one with nothing to set)
        assert!(!crate::studio_app::dispatch_test_redeem_json(&json.to_string()));
        assert!(!fire(&json!({ "name": "Empty", "obsSource": { "source": "Cam" } })));
    }

    #[test]
    fn the_form_draws_what_the_redeem_sets() {
        let mut s = Some(setting(json!({
            "source": "Gone", "visible": "show", "transition": "theater:pop", "volume": 0.5,
            "filters": { "Blur": { "enabled": "off", "settings": { "radius": 4 } } }
        })));
        let was = s.clone();
        let mut drawn = String::new();
        fn texts(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(t) => out.push_str(t.galley.text()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let out = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| assert!(!editor_ui(ui, &mut s)));
            });
            out.shapes.iter().for_each(|c| texts(&c.shape, &mut drawn));
        }
        assert_eq!(s, was, "showing it changes nothing");
        for t in ["Visibility", "Transition", "Volume", "Blur", "radius", "Timer"] {
            assert!(drawn.contains(t), "{t} in {drawn}");
        }
    }
}
