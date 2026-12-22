//! Application state: one `App` owns the engine, the director and every piece
//! of UI state; the windows only render snapshots of it. spec://vibe#gui-redesign

use crate::scene::{Scene, SceneInput};
use crate::schedule;
use crate::state::{self, Draft, SessionClock, Transport};
use crate::store::{Settings, Store};
use crate::strings::{self, Strings};
use crate::sun;
use crate::tray;
use crate::viz;
use crate::worlds::{self, Entry, Filter, NameError, Origin, Section, Tag, WorldMeta};
use slint::{Image, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use vibe_engine::i18n::{self, Lang};
use vibe_engine::{AutoEvolve, Bus, Command, Director, Engine, GenOptions, Library, Mode, Param, Preset, TimeOfDay};

use crate::{AppState, EventRow, KeyValue, MapPoint, ProductItem, SliderRow, WorldItem};

pub const USER_PRESETS: &str = "user_presets.toml";
pub const LAST_SESSION: &str = "last_session.toml";
const MAX_GENERATED: usize = 40;
pub const TOD: [TimeOfDay; 4] = TimeOfDay::CYCLE;
pub const FPS: [u32; 3] = [30, 15, 8];
pub const SLEEP_MINUTES: [u32; 6] = tray::SLEEP_MINUTES;
const AMBIENT: [Param; 5] = [Param::Brightness, Param::Density, Param::Warmth, Param::NoiseColor, Param::Decay];
const VOICES: [Param; 4] = [Param::Drone, Param::Pad, Param::Modal, Param::NoiseBed];
const SPACE: [Param; 1] = [Param::Space];
const EXPERT: [Param; 3] = [Param::TapeFeedback, Param::TapeWow, Param::Bloom];
const LEVEL_BARS: usize = 36;
const EVENT_ROWS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AfterFade {
    Nothing,
    Stop(schedule::StopAction),
}

/// What to do once a dirty draft is resolved.
#[derive(Clone, Debug, PartialEq)]
pub enum Pending {
    Apply { id: String, play: bool },
    Generate,
    /// lay an ambient over the current world (None = the world's own)
    Ambient(Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    DirtyLeave(Pending),
    ResetDraft,
    Save,
    Rename(String),
    Delete(String),
    /// files needed for full operation are missing or damaged (spec://vibe#integrity)
    Integrity(String),
    /// "world + ambient or world only" before switching to a world
    WorldAmbient(Pending),
}

// ───────────────────────── DuoHuman AI products banner (spec://vibe#promo) ─────────────────────────

/// The tray item leads here (the DuoHuman home page, by language).
pub fn products_url(lang: Lang) -> &'static str {
    PRODUCTS[0].site(lang)
}

/// One slide of the banner: a DuoHuman product with its site and promo video.
pub struct Product {
    pub site_en: &'static str,
    pub site_ru: &'static str,
    pub video_en: Option<&'static str>,
    pub video_ru: Option<&'static str>,
}

impl Product {
    pub fn site(&self, lang: Lang) -> &'static str {
        if lang == Lang::Ru {
            self.site_ru
        } else {
            self.site_en
        }
    }

    pub fn video(&self, lang: Lang) -> Option<&'static str> {
        if lang == Lang::Ru {
            self.video_ru
        } else {
            self.video_en
        }
    }
}

/// The slides, in order: DuoHuman, LogAgent, Pulse, SpaceMonitor. Names and one-line
/// descriptions are in `strings.rs` (`promo_products`, same order).
pub const PRODUCTS: [Product; 4] = [
    Product { site_en: "https://duohuman.ai/", site_ru: "https://duohuman.ai/ru", video_en: None, video_ru: None },
    Product {
        site_en: "https://logagent.duohuman.ai/",
        site_ru: "https://logagent.duohuman.ai/",
        video_en: Some("https://duohuman.ai/media/logagent/v2/logagent_promo_en.mp4"),
        video_ru: Some("https://duohuman.ai/media/logagent/v2/logagent_promo_ru.mp4"),
    },
    Product {
        site_en: "https://pulse.duohuman.ai/en",
        site_ru: "https://pulse.duohuman.ai/ru",
        video_en: Some("https://duohuman.ai/media/intro/v1/pulse_intro_full_en.mp4"),
        video_ru: Some("https://duohuman.ai/media/intro/v1/pulse_intro_full_ru.mp4"),
    },
    Product {
        site_en: "https://spacemonitor.duohuman.ai/en",
        site_ru: "https://spacemonitor.duohuman.ai/ru",
        video_en: Some("https://spacemonitor.duohuman.ai/promo/v2/spacemonitor_promo_en.mp4"),
        video_ru: Some("https://spacemonitor.duohuman.ai/promo/v2/spacemonitor_promo_ru.mp4"),
    },
];
/// Each slide stays this long before the next one (a click on the dots or arrows restarts it).
pub const PROMO_SLIDE_SEC: f32 = 7.0;
/// First appearance: after this much playback in total (not on the first day).
pub const PROMO_FIRST_LISTEN_SEC: f64 = 3600.0;
/// Next appearance: after this much more playback.
pub const PROMO_GAP_LISTEN_SEC: f64 = 2.0 * 3600.0;
/// At most this many appearances per run.
pub const PROMO_MAX_PER_RUN: u32 = 2;
/// The banner cannot be closed during its first seconds.
pub const PROMO_LOCK_SEC: f32 = 5.0;

/// Whether the banner is due: enough total playback, and not too often per run.
pub fn promo_due(listened_sec: f64, due_sec: f64, shown_this_run: u32) -> bool {
    listened_sec >= due_sec && shown_this_run < PROMO_MAX_PER_RUN
}

/// The banner on screen: seconds since it appeared and how many showed this run.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Promo {
    pub visible: bool,
    pub age: f32,
    pub shown: u32,
    /// the slide on screen (index into `PRODUCTS`) and seconds it has been there
    pub slide: usize,
    pub slide_age: f32,
}

impl Promo {
    pub fn show(&mut self) {
        *self = Promo { visible: true, age: 0.0, shown: self.shown + 1, slide: 0, slide_age: 0.0 };
    }

    pub fn step(&mut self, dt: f32) {
        if self.visible {
            let dt = dt.max(0.0);
            self.age += dt;
            self.slide_age += dt;
            if self.slide_age >= PROMO_SLIDE_SEC {
                self.go(self.slide + 1);
            }
        }
    }

    /// Show slide `i` (wraps around) and restart its timer.
    pub fn go(&mut self, i: usize) {
        self.slide = i % PRODUCTS.len();
        self.slide_age = 0.0;
    }

    /// Whole seconds until the close button works (0 = it works).
    pub fn lock_left(&self) -> i32 {
        (PROMO_LOCK_SEC - self.age).ceil().max(0.0) as i32
    }

    /// Close it; refused during the first seconds.
    pub fn close(&mut self) -> bool {
        if !self.visible || self.lock_left() > 0 {
            return false;
        }
        self.visible = false;
        true
    }

    /// Following a link counts as a look.
    pub fn engaged(&mut self) {
        self.visible = false;
    }
}

/// Covers: card image + full scene image (if any artwork).
pub struct Cover {
    pub card: Image,
    pub scene: Option<Image>,
}

pub struct App {
    pub engine: Option<Engine>,
    pub director: Director,
    pub presets: Vec<(Preset, Origin)>,
    pub hidden_presets: Vec<(Preset, Origin)>,
    pub current: Option<String>,
    pub lang: Lang,
    pub transport: Transport,
    pub clock: SessionClock,
    pub mode_lock: Option<Mode>,
    pub settings: Settings,
    pub store: Store,
    pub primitive_categories: Vec<usize>,
    pub loaded: usize,
    pub viz: viz::Visualizer,
    pub scene: Scene,
    pub tray: Option<tray::Tray>,
    pub library: Library,
    pub base_library: Library,
    pub seed: u64,
    pub engine_retry: Instant,
    pub fade: Option<(schedule::Fade, AfterFade)>,
    pub fade_gain: f32,
    pub sleep_deadline: Option<Instant>,
    pub sleep_minutes: u32,
    pub start_daily: schedule::Daily,
    pub stop_daily: schedule::Daily,
    pub clock_check: Instant,
    pub device_list: Vec<String>,
    pub user_loading: Option<std::sync::mpsc::Receiver<(Library, vibe_engine::UserLoadStats, u64)>>,
    pub user_sig: u64,
    pub user_check: Instant,
    pub user_stats: Option<vibe_engine::UserLoadStats>,
    pub packs: Option<vibe_engine::PackFile>,
    // ── resource packs (spec://vibe#resource-packs, #resource-updates) ──
    pub resources: vibe_engine::ResourceSet,
    pub updater: crate::resources::Updater,
    /// a new base library arrived while a user load was running → reload after it
    pub base_changed: bool,
    /// sha-256 of packs.toml (part of the user cache key)
    pub packs_hash: String,
    pub res_model: Rc<VecModel<KeyValue>>,
    // ── redesign ──
    pub assets: std::path::PathBuf,
    pub meta: Vec<WorldMeta>,
    pub entries: Vec<Entry>,
    pub filter: Filter,
    pub covers: HashMap<String, Cover>,
    pub cover_files: HashMap<String, Cover>,
    pub cover_jobs: Option<std::sync::mpsc::Receiver<(String, SharedPixelBuffer<Rgb8Pixel>)>>,
    pub draft: Option<Draft>,
    pub muted: bool,
    /// a Studio control edited the current draft (gates the leave dialog)
    pub studio_touched: bool,
    /// last session, re-applied once the user sound packs are known
    pub restore_preset: Option<Preset>,
    /// screenshot mode: never make a sound
    pub silent: bool,
    pub fullscreen: bool,
    pub pointer_at: Instant,
    pub main_visible: bool,
    pub mini_visible: bool,
    pub dialog: Option<Dialog>,
    pub toast: Option<(String, Instant)>,
    pub events: VecDeque<EventRow>,
    pub events_seen: Option<u64>,
    pub thunder_pending: bool,
    pub levels: VecDeque<f32>,
    pub radar_axis: Option<usize>,
    pub sound_filter: String,
    pub scene_t: f32,
    pub mist_shift: f32,
    pub presence: f32,
    pub frame_acc: f32,
    pub frame_ms: f32,
    pub fps_measured: f32,
    pub fps_count: u32,
    pub fps_since: Instant,
    pub scene_idle: bool,
    pub current_hue_for: Option<String>,
    // models (shared with the main window; the mini window reads plain properties)
    pub worlds_model: Rc<VecModel<WorldItem>>,
    pub mood_rows: Rc<VecModel<SliderRow>>,
    pub ambient_rows: Rc<VecModel<SliderRow>>,
    pub voice_rows: Rc<VecModel<SliderRow>>,
    pub space_rows: Rc<VecModel<SliderRow>>,
    pub expert_rows: Rc<VecModel<SliderRow>>,
    pub sound_rows: Rc<VecModel<SliderRow>>,
    pub event_rows: Rc<VecModel<EventRow>>,
    pub level_model: Rc<VecModel<f32>>,
    pub radar_model: Rc<VecModel<MapPoint>>,
    pub space_model: Rc<VecModel<MapPoint>>,
    pub diag_model: Rc<VecModel<KeyValue>>,
    pub chips_model: Rc<VecModel<SharedString>>,
    /// ambient presets (spec://vibe#ambients) and their catalog cards
    pub ambients: Vec<crate::ambients::Ambient>,
    pub ambients_model: Rc<VecModel<WorldItem>>,
    /// artwork files that failed to load (integrity check)
    pub missing_art: usize,
    /// cover whose palette tints the scene sparks (recomputed on change)
    pub palette_for: Option<String>,
    /// DuoHuman AI products banner schedule
    pub promo: Promo,
}

pub fn ss(s: &str) -> SharedString {
    SharedString::from(s)
}

pub fn string_model<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(|s| SharedString::from(s.as_ref())).collect::<Vec<_>>()))
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.002
}

/// Replace a model's rows only when they differ (no needless re-layout/repaint).
pub fn set_vec_if_changed<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    let same =
        model.row_count() == rows.len() && rows.iter().enumerate().all(|(i, r)| model.row_data(i).as_ref() == Some(r));
    if !same {
        model.set_vec(rows);
    }
}

/// Update a row model only where something changed (keeps drags smooth).
fn sync_rows(model: &VecModel<SliderRow>, rows: Vec<SliderRow>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (i, r) in rows.into_iter().enumerate() {
        if model.row_data(i).is_some_and(|o| o != r) {
            model.set_row_data(i, r);
        }
    }
}

impl App {
    pub fn s(&self) -> &'static Strings {
        strings::get(self.lang)
    }

    pub fn send(&mut self, cmds: Vec<Command>) {
        if let Some(e) = &mut self.engine {
            for c in cmds {
                if let Err(err) = e.send(c) {
                    tracing::warn!(%err, "command dropped");
                }
            }
        }
    }

    pub fn toast(&mut self, text: String) {
        self.toast = Some((text, Instant::now()));
    }

    // ───────────────────────── worlds ─────────────────────────

    pub fn find(&self, id: &str) -> Option<&(Preset, Origin)> {
        self.presets.iter().find(|(p, _)| p.id == id)
    }

    pub fn current_preset(&self) -> Option<&(Preset, Origin)> {
        self.current.as_deref().and_then(|id| self.find(id))
    }

    pub fn meta_of(&self, id: &str) -> Option<&WorldMeta> {
        self.meta.iter().find(|m| m.id == id)
    }

    pub fn world_name(&self, id: &str) -> String {
        self.find(id).map(|(p, _)| p.name(self.lang).to_string()).unwrap_or_else(|| self.s().unsaved_world.into())
    }

    pub fn rebuild_entries(&mut self) {
        self.entries =
            self.presets.iter().map(|(p, o)| Entry::new(p, *o, self.meta.iter().find(|m| m.id == p.id))).collect();
    }

    /// Visible catalog entries after the filter.
    pub fn filtered(&self) -> Vec<usize> {
        worlds::apply(&self.entries, &self.filter, &self.settings.favorites, &self.settings.recents)
            .into_iter()
            .filter(|&i| !matches!(&self.presets[i], (p, Origin::Builtin) if p.mode == Mode::Synth))
            .collect()
    }

    pub fn tags_text(&self, i: usize) -> String {
        let (p, o) = &self.presets[i];
        let s = self.s();
        let mut parts: Vec<String> = self
            .entries
            .get(i)
            .map(|e| e.tags.iter().take(2).map(|t| s.tags[*t as usize].to_string()).collect())
            .unwrap_or_default();
        match o {
            Origin::User => parts.insert(0, s.tag_user.into()),
            Origin::Generated => parts.insert(0, s.tag_generated.into()),
            Origin::Builtin => {}
        }
        if parts.is_empty() {
            parts.push(i18n::time_of_day(p.time_of_day.unwrap_or(TimeOfDay::Day), self.lang).into());
        }
        parts.join(" · ")
    }

    pub fn cover_for(&self, id: &str) -> Option<&Cover> {
        let meta = self.meta_of(id);
        // card art composed with its scene (load_cards) wins over the shared scene file
        if meta.is_some_and(|m| m.card.is_some()) {
            if let Some(c) = self.covers.get(id) {
                return Some(c);
            }
        }
        let file = meta.and_then(|m| m.cover.as_deref());
        file.and_then(|f| self.cover_files.get(f)).or_else(|| self.covers.get(id))
    }

    pub fn card_image(&self, id: &str) -> Image {
        self.cover_for(id).map(|c| c.card.clone()).unwrap_or_default()
    }

    pub fn refresh_worlds(&mut self) {
        let playing = self.transport == Transport::Playing;
        let items: Vec<WorldItem> = self
            .filtered()
            .into_iter()
            .map(|i| {
                let (p, o) = &self.presets[i];
                let selected = self.current.as_deref() == Some(p.id.as_str());
                WorldItem {
                    id: ss(&p.id),
                    name: ss(p.name(self.lang)),
                    tags: ss(&self.tags_text(i)),
                    cover: self.card_image(&p.id),
                    selected,
                    // in "ambient only" the world is silent: its ▶ must say "play"
                    playing: selected && playing && !self.settings.ambient_mode,
                    favorite: self.settings.is_favorite(&p.id),
                    user: *o == Origin::User,
                }
            })
            .collect();
        // keep identity when nothing changed: avoids re-creating card images
        let same = self.worlds_model.row_count() == items.len()
            && items.iter().enumerate().all(|(i, w)| {
                self.worlds_model.row_data(i).is_some_and(|o| {
                    o.id == w.id
                        && o.name == w.name
                        && o.tags == w.tags
                        && o.selected == w.selected
                        && o.playing == w.playing
                        && o.favorite == w.favorite
                        && o.cover == w.cover
                })
            });
        if !same {
            self.worlds_model.set_vec(items);
        }
        self.refresh_ambients();
    }

    /// Procedural covers for worlds without artwork, rendered on a worker thread.
    pub fn start_cover_jobs(&mut self) {
        let mut jobs: Vec<(String, u32, Vec<f32>, f32)> = self
            .presets
            .iter()
            .chain(self.hidden_presets.iter())
            .filter(|(p, _)| {
                self.meta_of(&p.id).and_then(|m| m.cover.as_ref()).is_none() && !self.covers.contains_key(&p.id)
            })
            .map(|(p, _)| {
                let t = self.director.resolve(p);
                let seed = p.id.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
                let bright = p.params.get("brightness").copied().unwrap_or(0.45);
                (p.id.clone(), seed, t.weights.to_vec(), bright)
            })
            .collect();
        // ambient cards: the abstract visualizer in the ambient's own palette
        let moods = self.director.moods();
        for a in &self.ambients {
            let key = crate::ambients::cover_key(&a.id);
            if self.covers.contains_key(&key) {
                continue;
            }
            let seed = key.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
            let w: Vec<f32> = moods.iter().map(|m| a.moods.get(m.key).copied().unwrap_or(0.0)).collect();
            let bright = a.params.get("brightness").copied().unwrap_or(0.45);
            jobs.push((key, seed, w, bright));
        }
        if jobs.is_empty() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.cover_jobs = Some(rx);
        std::thread::spawn(move || {
            for (id, seed, w, b) in jobs {
                let px = viz::cover_pixels(seed, &w, b);
                if tx.send((id, px)).is_err() {
                    return;
                }
            }
        });
    }

    /// Returns true when new covers arrived.
    pub fn poll_covers(&mut self) -> bool {
        let Some(rx) = &self.cover_jobs else { return false };
        let mut got = false;
        loop {
            match rx.try_recv() {
                Ok((id, px)) => {
                    let img = Image::from_rgb8(px);
                    self.covers.insert(id, Cover { card: img, scene: None });
                    got = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.cover_jobs = None;
                    break;
                }
            }
        }
        got
    }

    // ───────────────────────── playback ─────────────────────────

    pub fn master_target(&self) -> f32 {
        if self.transport == Transport::Playing && !self.muted && !self.silent {
            self.settings.master * self.fade_gain
        } else {
            0.0
        }
    }

    pub fn send_master(&mut self) {
        let v = self.master_target();
        self.send(vec![Command::SetLevel { bus: Bus::Master, value: v }]);
    }

    pub fn resync_engine(&mut self) {
        let mut c = self.director.view().commands();
        c.push(Command::SetLevel { bus: Bus::Master, value: self.master_target() });
        c.push(Command::SetLevel { bus: Bus::Synth, value: self.settings.synth_level });
        c.push(Command::SetLevel { bus: Bus::Samples, value: self.settings.samples_level });
        self.send(c);
    }

    fn set_transport(&mut self, t: Transport) {
        self.transport = t;
        self.clock.on_transport(t, Instant::now());
        self.send_master();
    }

    pub fn play(&mut self) {
        if self.transport == Transport::Playing {
            return;
        }
        if self.transport == Transport::Stopped {
            // restart the current scene from scratch (no morph)
            if let Some((p, _)) = self.current_preset().cloned() {
                let p = self.effective(&p);
                let c = self.director.apply(&p, 0.0);
                self.send(c);
            }
        }
        self.set_transport(Transport::Playing);
    }

    pub fn pause(&mut self) {
        if self.transport == Transport::Playing {
            self.set_transport(Transport::Paused);
        }
    }

    pub fn stop(&mut self) {
        self.set_transport(Transport::Stopped);
    }

    pub fn play_pause(&mut self) {
        if self.transport == Transport::Playing {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn set_mute(&mut self, m: bool) {
        self.muted = m;
        self.send_master();
    }

    pub fn mode_index(&self) -> usize {
        self.mode_lock.and_then(|m| Mode::ALL.iter().position(|x| *x == m)).map_or(0, |i| i + 1)
    }

    pub fn set_mode_index(&mut self, i: usize) {
        self.mode_lock = if i == 0 { None } else { Mode::ALL.get(i - 1).copied() };
        self.settings.mode_lock = self.mode_lock.map(|m| m.key().to_string());
        self.settings.ambient_mode = false;
        let mode = self.mode_lock.unwrap_or_else(|| self.current_preset().map_or(Mode::Full, |(p, _)| p.mode));
        tracing::info!(?mode, locked = self.mode_lock.is_some(), "mode selected");
        let c = self.director.set_mode(mode);
        self.send(c);
        self.apply_auto();
    }

    pub fn mode_names(&self) -> Vec<String> {
        let mut v = vec![self.s().mode_auto.to_string()];
        v.extend(Mode::ALL.iter().map(|m| i18n::mode(*m, self.lang).to_string()));
        v
    }

    /// Preset with the user's mode lock and the clock time of day applied.
    pub fn effective(&self, p: &Preset) -> Preset {
        let mut p = p.clone();
        if let Some(a) = self.current_ambient() {
            a.overlay(&mut p);
        }
        if let Some(m) = self.mode_lock {
            p.mode = m;
        }
        if self.settings.tod_auto {
            p.time_of_day = Some(self.clock_tod());
        }
        p
    }

    pub fn gen_options(&self) -> GenOptions {
        let tod = self.settings.tod_auto.then(|| self.clock_tod());
        GenOptions { mode: self.mode_lock, time_of_day: tod }
    }

    pub fn apply_auto(&mut self) {
        let auto = self.settings.auto_on.then(|| AutoEvolve {
            interval_s: self.settings.auto_min.max(0.5) * 60.0,
            morph_s: self.settings.morph_sec.max(1.0),
            options: self.gen_options(),
        });
        self.director.set_auto(auto);
    }

    // ───────────────────────── draft ─────────────────────────

    pub fn set_draft_base(&mut self, id: &str) {
        // a new base: nothing has been edited in the Studio against it yet
        self.studio_touched = false;
        self.draft = self.find(id).cloned().map(|(p, _)| {
            let p = self.effective(&p);
            Draft { base_id: id.to_string(), base: self.director.resolve(&p) }
        });
    }

    pub fn draft_dirty(&self) -> bool {
        match &self.draft {
            Some(d) => state::differs(&d.base, self.director.target(), self.settings.tod_auto),
            // a world without a saved origin (deleted / last session only) is always a draft
            None => self.current.is_none(),
        }
    }

    /// A studio edit happened: auto-change would overwrite it, so pause it.
    /// A Studio control changed the world (not the dock, not a morph).
    pub fn touch(&mut self) {
        self.studio_touched = true;
        self.on_edit();
    }

    pub fn on_edit(&mut self) {
        if self.settings.auto_on && self.draft_dirty() {
            self.settings.auto_on = false;
            self.director.set_auto(None);
            let t = self.s().auto_off_edit.to_string();
            self.toast(t);
        }
    }

    /// Ask before an action that replaces a dirty draft.
    pub fn guard(&mut self, then: Pending) -> bool {
        if state::confirm_leave(self.draft_dirty(), self.studio_touched, self.current.is_some()) {
            self.dialog = Some(Dialog::DirtyLeave(then));
            false
        } else {
            true
        }
    }

    // ───────────────────────── switching worlds ─────────────────────────

    /// Make `id` the active world. `play` starts playback; otherwise the
    /// transport is kept (a click while playing switches with a morph, while
    /// paused/stopped it only selects — no unexpected sound).
    pub fn apply_world(&mut self, id: &str, play: bool) {
        let Some((p, _)) = self.find(id).cloned() else { return };
        tracing::info!(id = %p.id, play, "world applied");
        // a nature world after an ambient: bring the nature sounds back
        if std::mem::take(&mut self.settings.ambient_mode) && self.mode_lock == Some(Mode::Synth) {
            self.mode_lock = None;
            self.settings.mode_lock = None;
        }
        if self.settings.auto_on {
            tracing::info!("auto-evolve off: user picked a world");
            self.settings.auto_on = false;
            self.director.set_auto(None);
        }
        let ep = self.effective(&p);
        let morph = if self.transport == Transport::Playing { self.settings.morph_sec } else { 0.0 };
        let c = self.director.apply(&ep, morph);
        self.send(c);
        self.current = Some(p.id.clone());
        self.set_draft_base(&p.id);
        self.settings.touch_recent(&p.id);
        if play && self.transport != Transport::Playing {
            // from Stop the scene was just applied fresh; don't re-apply in play()
            self.transport = Transport::Paused;
            self.play();
        }
    }

    // ───────────────────────── ambients (spec://vibe#ambients) ─────────────────────────

    pub fn current_ambient(&self) -> Option<&crate::ambients::Ambient> {
        let id = self.settings.ambient_id.as_deref()?;
        self.ambients.iter().find(|a| a.id == id)
    }

    /// Sound mode for a world about to start: with the ambient (the world's
    /// own mode) or only its nature sounds. Remembered as the default answer.
    pub fn set_world_ambient(&mut self, with_ambient: bool) {
        self.settings.world_with_ambient = with_ambient;
        self.settings.ambient_mode = false;
        self.mode_lock = (!with_ambient).then_some(Mode::Samples);
        self.settings.mode_lock = self.mode_lock.map(|m| m.key().to_string());
    }

    /// Choose the ambient laid over every world (None = each world's own).
    /// The current world keeps its nature sounds; only the synth layer morphs.
    pub fn apply_ambient(&mut self, id: Option<String>) {
        let id = id.filter(|i| self.ambients.iter().any(|a| &a.id == i));
        tracing::info!(ambient = ?id, "ambient selected");
        self.settings.ambient_id = id;
        // picking an ambient means listening to it: "ambient only" (owner request)
        self.mode_lock = Some(Mode::Synth);
        self.settings.mode_lock = Some(Mode::Synth.key().to_string());
        self.settings.ambient_mode = true;
        let Some(cur) = self.current.clone() else { return };
        let Some((p, _)) = self.find(&cur).cloned() else { return };
        let ep = self.effective(&p);
        let morph = if self.transport == Transport::Playing { self.settings.morph_sec } else { 0.0 };
        let c = self.director.apply(&ep, morph);
        self.send(c);
        self.set_draft_base(&cur);
    }

    /// Ambient cards: "the world's own" first, then the presets.
    pub fn refresh_ambients(&mut self) {
        let q = self.filter.query.trim().to_lowercase();
        let chosen = self.settings.ambient_id.clone();
        let playing = self.transport == Transport::Playing;
        let mut items = Vec::new();
        let own = self.s().ambient_own;
        if q.is_empty() || own.to_lowercase().contains(&q) {
            let cur = self.current.clone().unwrap_or_default();
            items.push(WorldItem {
                id: SharedString::default(),
                name: ss(own),
                tags: ss(self.s().ambient_own_hint),
                cover: self.card_image(&cur),
                selected: chosen.is_none(),
                playing: chosen.is_none() && playing,
                favorite: false,
                user: false,
            });
        }
        for a in &self.ambients {
            let (name, blurb) = (a.name(self.lang), a.blurb(self.lang));
            if !q.is_empty() && !name.to_lowercase().contains(&q) && !blurb.to_lowercase().contains(&q) {
                continue;
            }
            let sel = chosen.as_deref() == Some(a.id.as_str());
            items.push(WorldItem {
                id: ss(&a.id),
                name: ss(name),
                tags: ss(blurb),
                cover: self.covers.get(&crate::ambients::cover_key(&a.id)).map(|c| c.card.clone()).unwrap_or_default(),
                selected: sel,
                playing: sel && playing,
                favorite: false,
                user: false,
            });
        }
        set_vec_if_changed(&self.ambients_model, items);
    }

    pub fn generate(&mut self) {
        let opts = self.gen_options();
        let p = self.director.generate(opts);
        tracing::info!(id = %p.id, name = %p.name_en, mode = ?p.mode, "world generated");
        let morph = if self.transport == Transport::Playing { self.settings.morph_sec } else { 0.0 };
        let c = self.director.apply(&p, morph);
        self.send(c);
        self.push_generated(p.clone());
        self.current = Some(p.id.clone());
        self.set_draft_base(&p.id);
        if self.transport != Transport::Playing {
            self.transport = Transport::Paused;
            self.play();
        }
        let t = self.s().generated_toast.to_string();
        self.toast(t);
    }

    /// Generated worlds go first (newest first), capped.
    pub fn push_generated(&mut self, p: Preset) {
        self.presets.insert(0, (p, Origin::Generated));
        let n_gen = self.presets.iter().filter(|(_, o)| *o == Origin::Generated).count();
        if n_gen > MAX_GENERATED {
            if let Some(last) = self.presets.iter().rposition(|(_, o)| *o == Origin::Generated) {
                self.presets.remove(last);
            }
        }
        self.rebuild_entries();
    }

    pub fn run_pending(&mut self, p: Pending) {
        match p {
            Pending::Apply { id, play } => self.apply_world(&id, play),
            Pending::Generate => self.generate(),
            Pending::Ambient(id) => self.apply_ambient(id),
        }
    }

    // ───────────────────────── user worlds ─────────────────────────

    fn user_presets(&self) -> Vec<Preset> {
        self.presets
            .iter()
            .chain(self.hidden_presets.iter())
            .filter(|(_, o)| *o == Origin::User)
            .map(|(p, _)| p.clone())
            .collect()
    }

    fn persist_user(&self) -> Result<(), vibe_engine::VibeError> {
        self.store.save_presets(USER_PRESETS, &self.user_presets())
    }

    pub fn name_check(&self, name: &str, except: Option<&str>) -> Result<String, String> {
        let taken = self
            .presets
            .iter()
            .chain(self.hidden_presets.iter())
            .filter(|(p, _)| Some(p.id.as_str()) != except)
            .flat_map(|(p, _)| [p.name_en.as_str(), p.name_ru.as_str()]);
        worlds::validate_name(name, taken).map_err(|e| {
            let s = self.s();
            match e {
                NameError::Empty => s.name_empty,
                NameError::TooLong => s.name_long,
                NameError::Taken => s.name_taken,
            }
            .to_string()
        })
    }

    fn new_user_id(&self) -> String {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let mut id = format!("user-{t}");
        let mut n = 1;
        while self.find(&id).is_some() {
            id = format!("user-{t}-{n}");
            n += 1;
        }
        id
    }

    /// A free "Name — copy (n)".
    pub fn copy_name(&self, base: &str) -> String {
        let s = self.s();
        let mut n = 1;
        loop {
            let cand = if n == 1 {
                format!("{base} — {}", s.copy_suffix)
            } else {
                format!("{base} — {} {n}", s.copy_suffix)
            };
            if self.name_check(&cand, None).is_ok() {
                return cand;
            }
            n += 1;
        }
    }

    /// Save the live state as a new user world (or overwrite `overwrite`).
    /// On a write error nothing in memory is lost.
    pub fn save_world(&mut self, name: &str, overwrite: Option<String>) -> Result<String, String> {
        let name = self.name_check(name, overwrite.as_deref())?;
        let id = overwrite.clone().unwrap_or_else(|| self.new_user_id());
        let mut p = self.director.snapshot(&id, &name, &name);
        // keep the world's own mode, not the user's global mode lock
        if let Some((base, _)) = self.draft.as_ref().and_then(|d| self.find(&d.base_id)).cloned() {
            if self.mode_lock.is_some() {
                p.mode = base.mode;
            }
        }
        let before = (self.presets.clone(), self.current.clone());
        match &overwrite {
            Some(oid) => {
                if let Some(slot) = self.presets.iter_mut().find(|(q, o)| q.id == *oid && *o == Origin::User) {
                    slot.0 = p;
                }
            }
            None => {
                let pos = self.presets.iter().position(|(_, o)| *o != Origin::Generated).unwrap_or(self.presets.len());
                self.presets.insert(pos, (p, Origin::User));
            }
        }
        if let Err(e) = self.persist_user() {
            tracing::warn!(%e, "save failed");
            (self.presets, self.current) = before;
            return Err(format!("{}: {e}", self.s().save_failed));
        }
        self.current = Some(id.clone());
        self.set_draft_base(&id);
        self.settings.touch_recent(&id);
        self.rebuild_entries();
        Ok(name)
    }

    pub fn duplicate(&mut self, id: &str) -> Result<(), String> {
        let Some((src, _)) = self.find(id).cloned() else { return Ok(()) };
        let name = self.copy_name(src.name(self.lang));
        let mut p = src;
        p.id = self.new_user_id();
        p.name_en = name.clone();
        p.name_ru = name;
        p.needs.clear();
        let pos = self.presets.iter().position(|(_, o)| *o != Origin::Generated).unwrap_or(self.presets.len());
        self.presets.insert(pos, (p, Origin::User));
        if let Err(e) = self.persist_user() {
            self.presets.remove(pos);
            return Err(format!("{}: {e}", self.s().save_failed));
        }
        self.rebuild_entries();
        Ok(())
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = self.name_check(name, Some(id))?;
        let old = self.find(id).cloned();
        if let Some(slot) = self.presets.iter_mut().find(|(p, o)| p.id == id && *o == Origin::User) {
            slot.0.name_en = name.clone();
            slot.0.name_ru = name;
        }
        if let Err(e) = self.persist_user() {
            if let (Some(old), Some(slot)) = (old, self.presets.iter_mut().find(|(p, _)| p.id == id)) {
                *slot = old;
            }
            return Err(format!("{}: {e}", self.s().save_failed));
        }
        self.rebuild_entries();
        Ok(())
    }

    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        let Some(pos) = self.presets.iter().position(|(p, o)| p.id == id && *o == Origin::User) else { return Ok(()) };
        let removed = self.presets.remove(pos);
        if let Err(e) = self.persist_user() {
            self.presets.insert(pos, removed);
            return Err(format!("{}: {e}", self.s().save_failed));
        }
        self.settings.forget(id);
        if self.current.as_deref() == Some(id) {
            // keep playing the same sound; it is now an unsaved draft
            self.current = None;
            self.draft = None;
        }
        self.rebuild_entries();
        Ok(())
    }

    // ───────────────────────── time / schedule ─────────────────────────

    pub fn utc_offset_h() -> f64 {
        chrono::Local::now().offset().local_minus_utc() as f64 / 3600.0
    }

    pub fn location(&self) -> (f64, f64) {
        let (dlat, dlon) = sun::default_location(Self::utc_offset_h());
        (self.settings.lat.unwrap_or(dlat), self.settings.lon.unwrap_or(dlon))
    }

    fn sun_today(&self) -> sun::SunDay {
        let (lat, lon) = self.location();
        sun::sun_day(chrono::Local::now().date_naive(), lat, lon, Self::utc_offset_h())
    }

    pub fn clock_tod(&self) -> TimeOfDay {
        use chrono::Timelike;
        let now = chrono::Local::now();
        let minute = now.hour() as f64 * 60.0 + now.minute() as f64;
        sun::time_of_day(minute, self.sun_today(), self.settings.sun_shift_min)
    }

    pub fn sun_info(&self) -> String {
        let s = self.s();
        let now = i18n::time_of_day(self.clock_tod(), self.lang);
        match self.sun_today() {
            sun::SunDay::Normal { sunrise_min, sunset_min } => format!(
                "{}: {} {} · {} {} · {}: {}",
                s.today,
                s.sunrise,
                sun::fmt_hm(sunrise_min + self.settings.sun_shift_min),
                s.sunset,
                sun::fmt_hm(sunset_min + self.settings.sun_shift_min),
                s.now,
                now
            ),
            sun::SunDay::PolarDay => format!("{}: {} · {}: {}", s.today, s.polar_day, s.now, now),
            sun::SunDay::PolarNight => format!("{}: {} · {}: {}", s.today, s.polar_night, s.now, now),
        }
    }

    fn start_fade(&mut self, from: f32, to: f32, secs: u64, after: AfterFade) {
        self.fade_gain = from;
        self.fade = Some((schedule::Fade::new(from, to, Duration::from_secs(secs)), after));
    }

    pub fn go_to_sleep(&mut self, action: schedule::StopAction) {
        tracing::info!(?action, "going quiet");
        if self.transport == Transport::Playing {
            let g = self.fade_gain;
            self.start_fade(g, 0.0, 60, AfterFade::Stop(action));
        } else {
            schedule::run_power_action(action);
        }
    }

    pub fn tick_schedule(&mut self) {
        if let Some((f, after)) = self.fade {
            let (g, done) = f.value();
            self.fade_gain = g;
            self.send_master();
            if done {
                self.fade = None;
                if let AfterFade::Stop(action) = after {
                    self.stop();
                    self.fade_gain = 1.0;
                    schedule::run_power_action(action);
                }
            }
        }
        if let Some(t) = self.sleep_deadline {
            if Instant::now() >= t {
                self.sleep_deadline = None;
                self.sleep_minutes = 0;
                self.go_to_sleep(schedule::StopAction::Silence);
            }
        }
        if self.clock_check.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.clock_check = Instant::now();
        let now = chrono::Local::now();
        let (date, time) = (now.date_naive(), now.time());
        if self.settings.start_on {
            if let Some(at) = schedule::parse_hm(&self.settings.start_time) {
                if self.start_daily.due(date, time, at) && self.transport != Transport::Playing {
                    tracing::info!("scheduled start");
                    self.fade_gain = 0.0;
                    self.play();
                    self.start_fade(0.0, 1.0, 30, AfterFade::Nothing);
                }
            }
        }
        if self.settings.stop_on {
            if let Some(at) = schedule::parse_hm(&self.settings.stop_time) {
                if self.stop_daily.due(date, time, at) {
                    let action = self
                        .settings
                        .stop_action
                        .as_deref()
                        .and_then(schedule::StopAction::from_key)
                        .unwrap_or_default();
                    self.go_to_sleep(action);
                }
            }
        }
        if self.settings.tod_auto {
            let tod = self.clock_tod();
            if self.director.target().tod != tod {
                tracing::info!(?tod, "time of day from clock");
                let c = self.director.force_time_of_day(tod);
                self.send(c);
            }
        }
    }

    pub fn set_sleep_timer(&mut self, minutes: u32) {
        self.sleep_minutes = minutes;
        self.sleep_deadline = (minutes > 0).then(|| Instant::now() + Duration::from_secs(minutes as u64 * 60));
        if let Some(t) = &self.tray {
            t.set_sleep(minutes);
        }
    }

    // ───────────────────────── user sounds / engine ─────────────────────────

    pub fn user_roots(&self) -> Vec<std::path::PathBuf> {
        self.settings.user_sound_dirs.iter().filter(|d| !d.trim().is_empty()).map(|d| d.trim().into()).collect()
    }

    /// Background load of everything decoded on top of the base library:
    /// bundled folder packs (AuExtra) + the user's folders, optionally through
    /// the machine-bound decoded cache. spec://vibe#resource-packs
    pub fn start_user_load(&mut self) {
        use vibe_engine::resources as res;
        if self.user_loading.is_some() {
            return;
        }
        let roots = self.user_roots();
        let base = self.base_library.clone();
        let packs = self.packs.clone();
        let folder_groups = self.resources.folder_groups();
        let shipped = self.resources.folder_keys();
        let cache_on = self.settings.user_cache;
        let key_base = format!(
            "{}|{}|{}|{}",
            self.resources.folder_signature(),
            self.packs_hash,
            vibe_engine::library::decode_fingerprint(),
            res::USER_CACHE_VERSION
        );
        let data = crate::store::data_dir();
        let (tx, rx) = std::sync::mpsc::channel();
        self.user_loading = Some(rx);
        std::thread::spawn(move || {
            let sig = vibe_engine::user_dirs_signature(&roots);
            let key = format!("{sig:016x}|{key_base}");
            let secret = if cache_on {
                match vibe_engine::respack::load_or_create_secret(&data) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        tracing::warn!(%e, "user cache disabled: no install secret");
                        None
                    }
                }
            } else {
                None
            };
            let cached = secret.as_ref().and_then(|s| res::load_user_cache(&data, s, &key));
            let buckets = match cached {
                Some(b) => {
                    tracing::info!(buckets = b.len(), "user sounds from the local cache");
                    b
                }
                None => {
                    let user = res::without_shipped(vibe_engine::scan_user_dirs(&roots), &shipped);
                    let mut groups = folder_groups;
                    groups.extend(
                        user.into_iter().map(|(n, f)| (n, f.into_iter().map(vibe_engine::AudioSource::File).collect())),
                    );
                    let b = vibe_engine::decode_buckets(&groups, packs.as_ref());
                    if let Some(s) = &secret {
                        if let Err(e) = res::save_user_cache(&data, s, &key, &b) {
                            tracing::warn!(%e, "user cache not written");
                        }
                    }
                    b
                }
            };
            let mut lib = base;
            let stats = lib.add_buckets(buckets, packs.as_ref());
            let _ = tx.send((lib, stats, sig));
        });
    }

    /// Drop the decoded cache (setting switched off).
    pub fn clear_user_cache(&self) {
        let p = crate::store::data_dir().join(vibe_engine::resources::USER_CACHE_FILE);
        if p.exists() {
            if let Err(e) = std::fs::remove_file(&p) {
                tracing::warn!(%e, "user cache not removed");
            }
        }
    }

    pub fn check_updates(&mut self) {
        let url = self.settings.resource_url.clone();
        self.updater.check(&url, &self.resources);
    }

    pub fn download_updates(&mut self) {
        self.updater.download(self.assets.clone(), crate::store::data_dir());
    }

    /// New packs installed → new base library → reload the layers above it.
    pub fn poll_updates(&mut self) {
        let Some(base) = self.updater.poll() else { return };
        self.base_library = base.library;
        self.resources = base.resources;
        if self.user_loading.is_some() {
            self.base_changed = true;
        } else {
            self.start_user_load();
        }
    }

    pub fn res_status_text(&self) -> String {
        use crate::resources::{ErrorKind, PlanStatus, Status};
        let s = self.s();
        let mb = |b: u64| b as f64 / (1u64 << 20) as f64;
        let mut t = match &self.updater.status {
            Status::Idle if self.settings.resource_url.trim().is_empty() => s.res_no_source.to_string(),
            Status::Idle => s.res_not_checked.to_string(),
            Status::NoSource => s.res_no_source.to_string(),
            Status::Checking => s.res_checking.to_string(),
            Status::UpToDate => s.res_up_to_date.to_string(),
            Status::Available(_) => {
                let list: Vec<String> = self
                    .updater
                    .available()
                    .iter()
                    .map(|p| match p.installed {
                        Some(v) => format!("{} v{v} → v{}", p.pack.id, p.pack.version),
                        None => format!("{} v{}", p.pack.id, p.pack.version),
                    })
                    .collect();
                format!("{}: {}", s.res_available, list.join(", "))
            }
            Status::Downloading { id, done, total } => {
                format!("{} {id}: {:.1} / {:.1} MB", s.res_downloading, mb(*done), mb(*total))
            }
            Status::Installed(n) => format!("{}: {n}", s.res_installed),
            Status::Error(kind, detail) => {
                let i = match kind {
                    ErrorKind::BadUrl => 0,
                    ErrorKind::Network => 1,
                    ErrorKind::Manifest => 2,
                    ErrorKind::Integrity => 3,
                    ErrorKind::Disk => 4,
                };
                format!("{} ({detail})", s.res_errors[i])
            }
        };
        for p in self.updater.plan.iter().filter(|p| p.status == PlanStatus::NeedsNewerApp) {
            t.push_str(&format!(" · {} v{}: {}", p.pack.id, p.pack.version, s.res_needs_app));
        }
        t
    }

    /// Installed packs for the Resources / About panels.
    pub fn res_rows(&self) -> Vec<KeyValue> {
        let s = self.s();
        let mut rows: Vec<KeyValue> = crate::resources::pack_rows(&self.resources)
            .into_iter()
            .map(|(id, ver, origin, kind, bytes, n)| {
                let origin =
                    if origin == vibe_engine::PackOrigin::Downloaded { s.origin_downloaded } else { s.origin_bundled };
                let kind = if kind == vibe_engine::PackKind::Folder { s.kind_folder } else { s.kind_core };
                let v = format!(
                    "v{ver} · {origin} · {kind} · {n} {} · {:.1} MB",
                    s.files_word,
                    bytes as f64 / (1u64 << 20) as f64
                );
                KeyValue { key: ss(&id), value: ss(&v), dim: false }
            })
            .collect();
        if rows.is_empty() {
            rows.push(KeyValue { key: ss("—"), value: ss(s.res_loose), dim: true });
        }
        rows
    }

    /// One-line pack summary (Expert diagnostics).
    pub fn res_summary(&self) -> String {
        let s = self.s();
        if self.resources.packs.is_empty() {
            return s.res_loose.to_string();
        }
        let mut parts: Vec<String> = self
            .resources
            .packs
            .iter()
            .map(|i| {
                let o = if i.origin == vibe_engine::PackOrigin::Downloaded {
                    s.origin_downloaded
                } else {
                    s.origin_bundled
                };
                format!("{} v{} ({o})", i.pack.id, i.pack.version)
            })
            .collect();
        if !self.resources.errors.is_empty() {
            parts.push(format!("{} ✕", self.resources.errors.len()));
        }
        parts.join(", ")
    }

    pub fn poll_user_load(&mut self) -> bool {
        let Some(rx) = &self.user_loading else {
            if self.user_check.elapsed() >= Duration::from_secs(15) {
                self.user_check = Instant::now();
                if vibe_engine::user_dirs_signature(&self.user_roots()) != self.user_sig {
                    tracing::info!("user sound folders changed; reloading");
                    self.start_user_load();
                }
            }
            return false;
        };
        let Ok((lib, stats, sig)) = rx.try_recv() else { return false };
        // decided on the old category layout, before indices change
        let was_dirty = self.draft_dirty();
        self.user_loading = None;
        self.user_sig = sig;
        self.user_stats = Some(stats);
        self.library = lib.clone();
        self.loaded = lib.primitives.iter().map(|p| p.variants.len()).sum();
        self.primitive_categories = lib.primitives.iter().map(|p| p.category).collect();
        self.director.set_library(&lib);
        self.update_preset_availability();
        if let Some(p) = self.restore_preset.take() {
            // the last session may use pack categories that did not exist at start
            if !self.studio_touched && !self.director.is_morphing() {
                let ep = self.effective(&p);
                let c = self.director.apply(&ep, 0.0);
                self.send(c);
            }
            let touched = self.studio_touched;
            if let Some(id) = self.current.clone() {
                self.set_draft_base(&id);
                self.studio_touched = touched;
            }
        } else {
            match (self.current.clone(), was_dirty) {
                // new categories appended: a clean world is re-applied so it picks up
                // its pack sounds (e.g. AuExtra birds) right away, then rebased
                (Some(id), false) => {
                    if let Some((p, _)) = self.find(&id).cloned() {
                        if !self.director.is_morphing() {
                            let ep = self.effective(&p);
                            let c = self.director.apply(&ep, 0.0);
                            self.send(c);
                        }
                    }
                    self.set_draft_base(&id);
                }
                // a dirty one keeps its base; the activity vector is padded for the new categories
                (_, true) => {
                    let n = self.director.categories().len();
                    if let Some(d) = &mut self.draft {
                        d.base.activity.resize(n, 0.0);
                    }
                }
                _ => {}
            }
        }
        if let Some(e) = &mut self.engine {
            match e.replace_library(lib) {
                Ok(()) => self.resync_engine(),
                Err(err) => tracing::warn!(%err, "library swap failed"),
            }
        }
        self.start_cover_jobs();
        if std::mem::take(&mut self.base_changed) {
            // a resource update replaced the base while this load ran on the old one
            self.start_user_load();
        }
        true
    }

    /// Offer worlds whose `needs` are satisfied.
    pub fn update_preset_availability(&mut self) {
        let info = self.director.category_info();
        let cats = self.director.categories();
        let has = |c: &str| {
            cats.iter().position(|x| x == c).and_then(|i| info.get(i)).is_some_and(|ci| ci.has_bed || ci.has_event)
        };
        let ok = |p: &Preset| p.needs.iter().all(|c| has(c));
        let mut all: Vec<(Preset, Origin)> = std::mem::take(&mut self.presets);
        all.append(&mut self.hidden_presets);
        all.sort_by_key(|(_, o)| match o {
            Origin::Generated => 0,
            Origin::User => 1,
            Origin::Builtin => 2,
        });
        for item in all {
            if ok(&item.0) {
                self.presets.push(item);
            } else {
                self.hidden_presets.push(item);
            }
        }
        self.rebuild_entries();
    }

    pub fn user_info(&self) -> String {
        let s = self.s();
        match (&self.user_loading, &self.user_stats) {
            (Some(_), _) => s.user_loading.to_string(),
            (None, Some(st)) => format!(
                "{}: {} {} · {} {} ({} {}) · {} MB",
                s.user_found,
                st.files,
                s.files_word,
                st.categories,
                s.categories_word,
                st.pack_files,
                s.merged_word,
                st.bytes / (1 << 20)
            ),
            _ => String::new(),
        }
    }

    pub fn maintain_engine(&mut self) {
        match &mut self.engine {
            Some(e) => {
                if e.maintain() {
                    self.resync_engine();
                }
            }
            None => {
                if self.engine_retry.elapsed() >= Duration::from_secs(3) {
                    self.engine_retry = Instant::now();
                    if let Ok(e) =
                        Engine::start_with(self.library.clone(), self.seed, self.settings.audio_device.clone())
                    {
                        self.engine = Some(e);
                        self.resync_engine();
                    }
                }
            }
        }
    }

    // ───────────────────────── presentation ─────────────────────────

    /// "Night · Calm & Frozen · Rain, Wind"
    pub fn world_subtitle(&self) -> String {
        let view = self.director.view();
        let moods = self.director.moods();
        let mut ws: Vec<(usize, f32)> =
            view.weights.iter().copied().enumerate().filter(|(i, w)| *w > 0.05 && *i < moods.len()).collect();
        ws.sort_by(|a, b| b.1.total_cmp(&a.1));
        let names: Vec<String> = ws.iter().take(2).map(|(i, _)| i18n::mood(moods[*i].key, self.lang)).collect();
        let mut sounds: Vec<(usize, f32)> =
            view.activity.iter().copied().enumerate().filter(|(_, a)| *a > 0.05).collect();
        sounds.sort_by(|a, b| b.1.total_cmp(&a.1));
        let cats = self.director.categories();
        let snd: Vec<String> =
            sounds.iter().take(2).filter_map(|(i, _)| cats.get(*i)).map(|c| i18n::category(c, self.lang)).collect();
        let mut parts = vec![i18n::time_of_day(view.tod, self.lang).to_string()];
        if !names.is_empty() {
            parts.push(names.join(i18n::and(self.lang)));
        }
        if !snd.is_empty() && view.mode != Mode::Synth {
            parts.push(snd.join(", "));
        }
        let mut s = parts.join(" · ");
        if self.settings.auto_on {
            s = format!("{} · {s}", self.s().journey);
        }
        if let Some(t) = self.sleep_deadline {
            let m = t.saturating_duration_since(Instant::now()).as_secs().div_ceil(60);
            s = format!("{s} · {} {m} {}", self.s().sleep_in, self.s().minutes);
        }
        s
    }

    pub fn world_chips(&self) -> Vec<String> {
        let view = self.director.view();
        let moods = self.director.moods();
        let mut ws: Vec<(usize, f32)> =
            view.weights.iter().copied().enumerate().filter(|(i, w)| *w > 0.05 && *i < moods.len()).collect();
        ws.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut v: Vec<String> = ws.iter().take(2).map(|(i, _)| i18n::mood(moods[*i].key, self.lang)).collect();
        v.push(i18n::mode(view.mode, self.lang).to_string());
        if let Some(a) = self.current_ambient() {
            v.push(a.name(self.lang).to_string());
        }
        v
    }

    pub fn state_text(&self) -> String {
        let s = self.s();
        if self.director.is_morphing() && self.transport == Transport::Playing {
            return s.state_morphing.into();
        }
        match self.transport {
            Transport::Playing => s.state_playing,
            Transport::Paused => s.state_paused,
            Transport::Stopped => s.state_stopped,
        }
        .into()
    }

    fn slider_rows(&self, params: &[Param]) -> Vec<SliderRow> {
        let view = self.director.view();
        let resolved = view.resolved_params(self.director.moods());
        let target = self.director.target();
        params
            .iter()
            .map(|p| SliderRow {
                key: p.idx() as i32,
                label: ss(i18n::param(*p, self.lang)),
                value: resolved[p.idx()],
                enabled: true,
                overridden: target.overrides[p.idx()].is_some(),
                hint: ss(strings::param_hint(*p, self.lang)),
                note: SharedString::new(),
            })
            .collect()
    }

    fn sound_rows_vec(&self) -> Vec<SliderRow> {
        let view = self.director.view();
        let info = self.director.category_info();
        let q = self.sound_filter.trim().to_lowercase();
        let s = self.s();
        self.director
            .categories()
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let label = i18n::category(c, self.lang);
                if !q.is_empty() && !label.to_lowercase().contains(&q) && !c.contains(&q) {
                    return None;
                }
                let has = info.get(i).is_some_and(|ci| ci.has_bed || ci.has_event);
                let note = if !has {
                    s.no_files
                } else if c.starts_with(vibe_engine::USER_PREFIX) {
                    s.user_sound
                } else {
                    ""
                };
                Some(SliderRow {
                    key: i as i32,
                    label: ss(&label),
                    value: view.activity.get(i).copied().unwrap_or(0.0),
                    enabled: has,
                    overridden: false,
                    hint: SharedString::new(),
                    note: ss(note),
                })
            })
            .collect()
    }

    fn mood_rows_vec(&self) -> Vec<SliderRow> {
        let view = self.director.view();
        let s = self.s();
        self.director
            .moods()
            .iter()
            .enumerate()
            .map(|(i, m)| SliderRow {
                key: i as i32,
                label: ss(&i18n::mood(m.key, self.lang)),
                value: view.weights.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0),
                enabled: true,
                overridden: false,
                hint: ss(s.mood_hints.get(i).copied().unwrap_or("")),
                note: SharedString::new(),
            })
            .collect()
    }

    /// Radar geometry in the 200×200 viewbox (centre 100, radius 70).
    pub fn radar(&self) -> (String, Vec<MapPoint>) {
        let view = self.director.view();
        let moods = self.director.moods();
        let n = moods.len().min(6);
        let mut path = String::new();
        let mut pts = Vec::new();
        let mut any = false;
        for (i, m) in moods.iter().enumerate().take(n) {
            let w = view.weights.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            any |= w > 0.001;
            let a = (-90.0 + 60.0 * i as f32).to_radians();
            let (x, y) = (100.0 + a.cos() * 70.0 * w, 100.0 + a.sin() * 70.0 * w);
            path += &format!("{}{x:.1} {y:.1} ", if i == 0 { "M" } else { "L" });
            pts.push(MapPoint {
                x: x / 200.0,
                y: y / 200.0,
                label: ss(&i18n::mood(m.key, self.lang)),
                value: ss(&format!("{}", (w * 100.0).round())),
                lx: (100.0 + a.cos() * 92.0) / 200.0,
                ly: (100.0 + a.sin() * 92.0) / 200.0,
                strong: w > 0.001,
            });
        }
        if any {
            path.push('Z');
        } else {
            path.clear();
        }
        (path, pts)
    }

    /// Press picks the nearest axis; moving sets its weight by projection.
    pub fn radar_drag(&mut self, x: f32, y: f32, phase: i32) {
        if phase == 0 || self.radar_axis.is_none() {
            let ang = y.atan2(x).to_degrees() + 90.0;
            let axis = ((ang / 60.0).round() as i32).rem_euclid(6) as usize;
            self.radar_axis = Some(axis);
        }
        if let Some(axis) = self.radar_axis {
            let a = (-90.0 + 60.0 * axis as f32).to_radians();
            let v = (x * a.cos() + y * a.sin()).clamp(0.0, 1.0);
            let c = self.director.set_mood_weight(axis, v);
            self.send(c);
            self.on_edit();
        }
    }

    /// Conditional map of near/far sources (no real coordinates exist).
    fn space_points(&self) -> Vec<MapPoint> {
        let view = self.director.view();
        let cats = self.director.categories();
        let info = self.director.category_info();
        let (near, far) = (view.distance[0], view.distance[1].max(view.distance[0]));
        let mut out = Vec::new();
        let mut k = 0usize;
        for (i, a) in view.activity.iter().enumerate() {
            if *a <= 0.05 || !info.get(i).is_some_and(|c| c.has_bed || c.has_event) {
                continue;
            }
            let ang = k as f32 * 2.399_963; // golden angle
            let mix = ((k * 37 % 11) as f32 / 10.0).clamp(0.0, 1.0);
            let r = 0.12 + 0.36 * (near + (far - near) * mix);
            out.push(MapPoint {
                x: 0.5 + ang.cos() * r,
                y: 0.5 + ang.sin() * r,
                label: ss(&cats.get(i).map(|c| i18n::category(c, self.lang)).unwrap_or_default()),
                value: SharedString::new(),
                lx: 0.0,
                ly: 0.0,
                strong: *a > 0.5,
            });
            k += 1;
            if k >= 10 {
                break;
            }
        }
        out
    }

    fn diagnostics(&self) -> Vec<KeyValue> {
        let s = self.s();
        let kv = |k: &str, v: String, dim: bool| KeyValue { key: ss(k), value: ss(&v), dim };
        let mut v = vec![
            kv(s.diag_loaded, self.loaded.to_string(), false),
            kv(s.diag_categories, self.director.categories().len().to_string(), false),
        ];
        match &self.engine {
            Some(e) => {
                let t = e.telemetry();
                v.push(kv(s.diag_rate, format!("{} Hz", e.sample_rate), false));
                v.push(kv(s.diag_device, e.device_name.clone(), false));
                v.push(kv(s.diag_events, t.events_total.load(Ordering::Relaxed).to_string(), false));
            }
            None => v.push(kv(s.diag_device, s.audio_error.into(), true)),
        }
        v.push(kv(s.diag_last, self.events.front().map(|e| e.name.to_string()).unwrap_or_else(|| "—".into()), false));
        let ui = self.user_info();
        if !ui.is_empty() {
            v.push(kv(s.diag_user, ui, false));
        }
        v.push(kv(s.diag_resources, self.res_summary(), self.resources.packs.is_empty()));
        if self.scene_idle {
            v.push(kv(s.diag_frame, s.scene_paused.into(), true));
        } else {
            v.push(kv(s.diag_frame, format!("{:.1} ms", self.frame_ms), false));
            v.push(kv(s.diag_fps, format!("{:.0}", self.fps_measured), false));
        }
        v.push(kv(s.diag_renderer, s.diag_renderer_value.into(), false));
        v.push(kv(s.diag_underruns, s.not_available.into(), true));
        v
    }

    /// Track real events (telemetry is polled; several between polls are counted).
    fn poll_events(&mut self) {
        let Some(e) = &self.engine else { return };
        let t = e.telemetry();
        let total = t.events_total.load(Ordering::Relaxed);
        let last = t.last_event.load(Ordering::Relaxed) as usize;
        let prev = self.events_seen.replace(total);
        let Some(prev) = prev else { return };
        if total <= prev || last == 0 {
            return;
        }
        let cat = self.primitive_categories.get(last - 1).and_then(|c| self.director.categories().get(*c)).cloned();
        if cat.as_deref() == Some("thunder") {
            self.thunder_pending = true;
        }
        let mut name = cat.map(|c| i18n::category(&c, self.lang)).unwrap_or_else(|| "—".into());
        let n = total - prev;
        if n > 1 {
            name = format!("{name} (+{})", n - 1);
        }
        self.events
            .push_front(EventRow { time: ss(&chrono::Local::now().format("%H:%M:%S").to_string()), name: ss(&name) });
        self.events.truncate(EVENT_ROWS);
    }

    /// Fill every AppState property that does not change per frame
    /// (labels, selector models). On start and on language change.
    pub fn refresh_static(&mut self, st: &AppState<'_>) {
        let s = self.s();
        st.set_mode_names(string_model(self.mode_names()));
        st.set_mode_tips(string_model(s.mode_tips));
        st.set_section_names(string_model(s.sections));
        st.set_tag_names(string_model(s.tags));
        st.set_tod_names(string_model(TOD.iter().map(|t| i18n::time_of_day(*t, self.lang))));
        st.set_style_names(string_model(s.styles));
        st.set_stop_action_names(string_model(s.stop_actions));
        let sleep: Vec<String> = SLEEP_MINUTES
            .iter()
            .map(|m| if *m == 0 { s.sleep_off.to_string() } else { format!("{m} {}", s.minutes) })
            .collect();
        st.set_sleep_names(string_model(sleep));
        st.set_hotkeys(ModelRc::new(VecModel::from(
            s.hotkeys.iter().map(|(k, v)| KeyValue { key: ss(k), value: ss(v), dim: false }).collect::<Vec<_>>(),
        )));
        st.set_lang_index(if self.lang == Lang::Ru { 1 } else { 0 });
        st.set_promo_items(ModelRc::new(VecModel::from(
            s.promo_products
                .iter()
                .zip(PRODUCTS.iter())
                .map(|((name, blurb), p)| ProductItem {
                    name: ss(name),
                    blurb: ss(blurb),
                    has_video: p.video(self.lang).is_some(),
                })
                .collect::<Vec<_>>(),
        )));
        // About (spec://vibe#about)
        let version = match option_env!("IRIDIUM_COMMIT").filter(|c| !c.is_empty()) {
            Some(c) => format!("{} {} · {} {c}", s.about_version, crate::resources::APP_VERSION, s.about_build),
            None => format!("{} {}", s.about_version, crate::resources::APP_VERSION),
        };
        st.set_about_version(ss(&version));
        st.set_about_engine(ss(s.about_engine));
        self.refresh_devices(st);
        self.mood_rows.set_vec(self.mood_rows_vec());
        self.ambient_rows.set_vec(self.slider_rows(&AMBIENT));
        self.voice_rows.set_vec(self.slider_rows(&VOICES));
        self.space_rows.set_vec(self.slider_rows(&SPACE));
        self.expert_rows.set_vec(self.slider_rows(&EXPERT));
        self.sound_rows.set_vec(self.sound_rows_vec());
        self.worlds_model.set_vec(Vec::new());
        self.refresh_worlds();
        if let Some(t) = &self.tray {
            t.set_labels(s, &self.mode_names());
        }
        self.refresh_tray_worlds();
    }

    pub fn refresh_tray_worlds(&mut self) {
        let shown: Vec<usize> = (0..self.presets.len()).filter(|i| self.presets[*i].1 != Origin::Generated).collect();
        let names: Vec<String> = shown.iter().map(|i| self.presets[*i].0.name(self.lang).to_string()).collect();
        let cur = self.current.as_deref().and_then(|id| shown.iter().position(|i| self.presets[*i].0.id == id));
        if let Some(t) = &mut self.tray {
            t.set_presets(&names, cur);
        }
    }

    /// World id behind tray menu entry `i` (generated worlds are not listed).
    pub fn tray_world(&self, i: usize) -> Option<String> {
        self.presets.iter().filter(|(_, o)| *o != Origin::Generated).nth(i).map(|(p, _)| p.id.clone())
    }

    pub fn refresh_devices(&mut self, st: &AppState<'_>) {
        let s = self.s();
        self.device_list = vibe_engine::output_devices();
        let mut rows = vec![s.device_default.to_string()];
        rows.extend(self.device_list.iter().cloned());
        let idx = match &self.settings.audio_device {
            None => 0,
            Some(d) => self.device_list.iter().position(|x| x == d).map_or(0, |i| i as i32 + 1),
        };
        st.set_devices(string_model(rows));
        st.set_device_index(idx);
        st.set_device_label(ss(self.settings.audio_device.as_deref().unwrap_or(s.device_default)));
    }

    /// Settings fields edited as text: pushed once (and on language change).
    pub fn refresh_settings_fields(&self, st: &AppState<'_>) {
        let (lat, lon) = self.location();
        st.set_lat(ss(&format!("{lat:.4}")));
        st.set_lon(ss(&format!("{lon:.4}")));
        st.set_sun_shift(ss(&format!("{}", self.settings.sun_shift_min)));
        st.set_start_on(self.settings.start_on);
        st.set_start_time(ss(&self.settings.start_time));
        st.set_stop_on(self.settings.stop_on);
        st.set_stop_time(ss(&self.settings.stop_time));
        let act = self.settings.stop_action.as_deref().and_then(schedule::StopAction::from_key).unwrap_or_default();
        st.set_stop_action_index(schedule::StopAction::ALL.iter().position(|x| *x == act).unwrap_or(0) as i32);
        st.set_user_dirs(ss(&self.settings.user_sound_dirs.join("\n")));
        st.set_res_url(ss(&self.settings.resource_url));
    }

    fn style_index(&self) -> i32 {
        match self.settings.viz_style.as_deref() {
            None | Some("scene") => 0,
            Some(k) => viz::Style::ALL.iter().position(|s| s.key() == k).map_or(0, |i| i as i32 + 1),
        }
    }

    pub fn living_scene(&self) -> bool {
        self.style_index() == 0
    }

    /// Live values (20 Hz): playback, world, studio rows, settings toggles.
    pub fn sync(&mut self, st: &AppState<'_>) {
        self.poll_events();
        let view = self.director.view();
        st.set_transport(self.transport.index());
        st.set_state_text(ss(&self.state_text()));
        st.set_elapsed(ss(&self.clock.text(Instant::now())));
        st.set_mode_index(self.mode_index() as i32);
        if !close(st.get_master(), self.settings.master) {
            st.set_master(self.settings.master);
        }
        st.set_muted(self.muted);
        if !close(st.get_variety(), view.variety) {
            st.set_variety(view.variety);
        }
        st.set_morph_progress(if self.director.is_morphing() {
            self.director.morph_progress().unwrap_or(-1.0)
        } else {
            -1.0
        });
        st.set_engine_ok(self.engine.is_some());
        st.set_fullscreen(self.fullscreen);
        st.set_controls_visible(self.pointer_at.elapsed() < Duration::from_secs(3));

        // active world
        let id = self.current.clone().unwrap_or_default();
        st.set_world_id(ss(&id));
        let name = match self.current_preset() {
            Some((p, _)) => p.name(self.lang).to_string(),
            None => self.s().unsaved_world.into(),
        };
        let dirty = self.draft_dirty();
        let meta = self.meta_of(&id);
        // only the chosen ambient plays: Immersion and the dock name the ambient
        if let Some(a) = self.ambient_only() {
            st.set_world_name(ss(a.name(self.lang)));
            st.set_world_collection(ss(&self.s().ambient_collection.to_uppercase()));
            st.set_world_blurb(ss(a.blurb(self.lang)));
        } else {
            st.set_world_name(ss(&name));
            st.set_world_collection(ss(&meta.map(|m| m.collection(self.lang).to_uppercase()).unwrap_or_default()));
            st.set_world_blurb(ss(meta.map(|m| m.blurb(self.lang)).unwrap_or_default()));
        }
        st.set_world_subtitle(ss(&self.world_subtitle()));
        set_vec_if_changed(&self.chips_model, self.world_chips().iter().map(|c| ss(c)).collect());
        let thumb = self.scene_cover().map(|c| c.card.clone()).unwrap_or_default();
        if st.get_world_thumb() != thumb {
            st.set_world_thumb(thumb);
        }
        let cover = self.scene_cover().and_then(|c| c.scene.clone());
        let cover_mode = cover.is_some() && self.living_scene();
        st.set_scene_cover_mode(cover_mode);
        st.set_animation(self.settings.scene_animation);
        if !self.settings.scene_animation {
            // artwork when the world has it, otherwise its procedural cover
            let still = cover.clone().unwrap_or_else(|| self.card_image(&id));
            if st.get_scene_still() != still {
                st.set_scene_still(still);
            }
        }
        if let Some(c) = cover {
            if st.get_scene_cover() != c {
                st.set_scene_cover(c);
            }
        }

        // studio
        st.set_draft_base_name(ss(&self.draft.as_ref().map(|d| self.world_name(&d.base_id)).unwrap_or(name)));
        st.set_draft_dirty(dirty);
        st.set_draft_base_user(
            self.draft.as_ref().and_then(|d| self.find(&d.base_id)).is_some_and(|(_, o)| *o == Origin::User),
        );
        // only the visible screen is kept live (no hidden re-layouts)
        let (page, tab) = (st.get_page(), st.get_studio_tab());
        if page == 2 {
            match tab {
                0 => {
                    sync_rows(&self.mood_rows, self.mood_rows_vec());
                    let (path, pts) = self.radar();
                    st.set_radar_path(ss(&path));
                    set_vec_if_changed(&self.radar_model, pts);
                }
                1 => sync_rows(&self.sound_rows, self.sound_rows_vec()),
                2 => {
                    sync_rows(&self.ambient_rows, self.slider_rows(&AMBIENT));
                    sync_rows(&self.voice_rows, self.slider_rows(&VOICES));
                }
                3 => {
                    sync_rows(&self.space_rows, self.slider_rows(&SPACE));
                    set_vec_if_changed(&self.space_model, self.space_points());
                }
                5 => {
                    sync_rows(&self.expert_rows, self.slider_rows(&EXPERT));
                    set_vec_if_changed(&self.diag_model, self.diagnostics());
                }
                _ => {}
            }
        }
        st.set_tod_index(TOD.iter().position(|t| *t == view.tod).unwrap_or(1) as i32);
        st.set_tod_auto(self.settings.tod_auto);
        st.set_synth_level(self.settings.synth_level);
        st.set_samples_level(self.settings.samples_level);
        st.set_distance_near(view.distance[0]);
        st.set_distance_far(view.distance[1]);
        st.set_animate_depth(view.animate[0]);
        st.set_animate_rate(view.animate[1]);
        st.set_auto_on(self.settings.auto_on);
        st.set_auto_min(self.settings.auto_min);
        st.set_morph_sec(self.settings.morph_sec);
        set_vec_if_changed(&self.event_rows, self.events.iter().cloned().collect());
        let total = self.engine.as_ref().map_or(0, |e| e.telemetry().events_total.load(Ordering::Relaxed));
        st.set_events_total(ss(&total.to_string()));
        st.set_last_event(self.events.front().map(|e| e.name.clone()).unwrap_or_else(|| ss("—")));
        // settings
        st.set_style_index(self.style_index());
        st.set_fps_index(FPS.iter().position(|f| *f == self.settings.viz_fps).unwrap_or(0) as i32);
        st.set_reduced_motion(self.settings.reduced_motion);
        st.set_close_to_tray(self.settings.close_to_tray);
        st.set_mini_on_top(self.settings.mini_on_top);
        st.set_restore_session(self.settings.restore_session);
        st.set_ask_world_ambient(self.settings.ask_world_ambient);
        st.set_sun_info(ss(&self.sun_info()));
        st.set_user_info(ss(&self.user_info()));
        st.set_res_status(ss(&self.res_status_text()));
        st.set_res_progress(self.updater.progress());
        st.set_res_busy(self.updater.busy());
        st.set_res_can_download(!self.updater.busy() && !self.updater.available().is_empty());
        st.set_res_auto_check(self.settings.resource_auto_check);
        st.set_user_cache(self.settings.user_cache);
        if page == 3 {
            set_vec_if_changed(&self.res_model, self.res_rows());
        }
        st.set_sleep_index(SLEEP_MINUTES.iter().position(|m| *m == self.sleep_minutes).unwrap_or(0) as i32);
        st.set_autostart(self.settings.autostart);
        st.set_autostart_play(self.settings.autostart_play);
        let s = self.s();
        let dev = self
            .engine
            .as_ref()
            .map(|e| format!("{}: {}", s.device_now, e.device_name))
            .unwrap_or_else(|| s.audio_error.to_string());
        st.set_device_current(ss(&dev));

        // toast / dialog
        match &self.toast {
            Some((t, at)) if at.elapsed() < Duration::from_millis(3500) => st.set_toast(ss(t)),
            Some(_) => {
                self.toast = None;
                st.set_toast(SharedString::new());
            }
            None => st.set_toast(SharedString::new()),
        }
        if page == 1 {
            self.refresh_worlds();
            st.set_worlds_count(ss(&strings::worlds_count(self.filtered().len(), self.lang)));
        }
        if let Some(t) = &self.tray {
            t.set_state(self.transport.index(), self.mode_index(), self.main_visible);
        }
    }

    /// Subset for the compact player window.
    pub fn sync_mini(&self, st: &AppState<'_>) {
        st.set_transport(self.transport.index());
        st.set_state_text(ss(&self.state_text()));
        st.set_elapsed(ss(&self.clock.text(Instant::now())));
        if !close(st.get_master(), self.settings.master) {
            st.set_master(self.settings.master);
        }
        st.set_muted(self.muted);
        st.set_mini_on_top(self.settings.mini_on_top);
        let name = match self.ambient_only() {
            Some(a) => a.name(self.lang).to_string(),
            None => self
                .current_preset()
                .map(|(p, _)| p.name(self.lang).to_string())
                .unwrap_or_else(|| self.s().unsaved_world.into()),
        };
        st.set_world_name(ss(&name));
        st.set_world_subtitle(ss(&self.world_subtitle()));
        let thumb = self.scene_cover().map(|c| c.card.clone()).unwrap_or_default();
        if st.get_world_thumb() != thumb {
            st.set_world_thumb(thumb);
        }
    }

    pub fn show_dialog(&self, st: &AppState<'_>) {
        let s = self.s();
        let set = |kind: i32, title: &str, text: &str, a: &str, b: &str, c: &str| {
            st.set_dialog(kind);
            st.set_dialog_title(ss(title));
            st.set_dialog_text(ss(text));
            st.set_dialog_a(ss(a));
            st.set_dialog_b(ss(b));
            st.set_dialog_c(ss(c));
            st.set_dialog_error(SharedString::new());
        };
        match &self.dialog {
            None => st.set_dialog(0),
            Some(Dialog::DirtyLeave(_)) => {
                set(1, s.draft_leave_title, s.draft_leave_text, s.discard_switch, s.save_copy_switch, s.stay)
            }
            Some(Dialog::ResetDraft) => set(1, s.reset_title, s.reset_text, s.reset_do, "", s.cancel),
            Some(Dialog::Save) => {
                let base = self.draft.as_ref().and_then(|d| self.find(&d.base_id));
                let user_base = base.is_some_and(|(_, o)| *o == Origin::User);
                let suggested = match base {
                    Some((p, Origin::User)) => p.name(self.lang).to_string(),
                    Some((p, _)) => self.copy_name(p.name(self.lang)),
                    None => self.copy_name(s.unsaved_world),
                };
                let over = if user_base {
                    format!("{} «{}»", s.overwrite, base.map(|(p, _)| p.name(self.lang)).unwrap_or(""))
                } else {
                    String::new()
                };
                set(2, s.save_title, s.save_text, s.save_copy, &over, s.cancel);
                st.set_dialog_input(ss(&suggested));
            }
            Some(Dialog::Rename(id)) => {
                set(2, s.rename_title, "", s.rename_do, "", s.cancel);
                st.set_dialog_input(ss(&self.world_name(id)));
            }
            Some(Dialog::WorldAmbient(_)) => {
                set(1, s.world_amb_title, s.world_amb_text, s.world_amb_with, s.world_amb_only, s.cancel)
            }
            Some(Dialog::Integrity(list)) => {
                let text = format!("{}\n\n{list}\n\n{}", s.integrity_intro, s.integrity_hint);
                set(1, s.integrity_title, &text, s.integrity_update, "", s.integrity_continue);
            }
            Some(Dialog::Delete(id)) => {
                set(
                    1,
                    &format!("{} «{}»", s.delete_title, self.world_name(id)),
                    s.delete_text,
                    s.delete_do,
                    "",
                    s.cancel,
                );
            }
        }
    }

    // ───────────────────────── scene ─────────────────────────

    fn activity_of(&self, keys: &[&str]) -> f32 {
        let view = self.director.view();
        let cats = self.director.categories();
        let info = self.director.category_info();
        keys.iter()
            .filter_map(|k| cats.iter().position(|c| c == k))
            .filter(|i| info.get(*i).is_some_and(|c| c.has_bed || c.has_event))
            .map(|i| view.activity.get(i).copied().unwrap_or(0.0))
            .fold(0.0, f32::max)
    }

    /// Level bars from real peaks, advanced together with a scene frame so the
    /// window is redrawn once per frame (not by two unsynchronised clocks).
    fn update_levels(&mut self) {
        let Some(e) = &self.engine else { return };
        let (l, r) = e.telemetry().peaks();
        self.levels.push_back(l.max(r).sqrt().min(1.0));
        while self.levels.len() > LEVEL_BARS {
            self.levels.pop_front();
        }
        if self.level_model.row_count() != self.levels.len() {
            self.level_model.set_vec(self.levels.iter().copied().collect::<Vec<_>>());
        } else {
            for (i, v) in self.levels.iter().enumerate() {
                if self.level_model.row_data(i) != Some(*v) {
                    self.level_model.set_row_data(i, *v);
                }
            }
        }
    }

    /// Advance the visuals; returns true when a new frame was produced.
    pub fn render_scene(&mut self, st: &AppState<'_>, dt: f32, visible: bool) -> bool {
        let playing = self.transport == Transport::Playing;
        let k = 1.0 - (-dt / 0.5).exp();
        self.presence += ((if playing { 1.0 } else { 0.0 }) - self.presence) * k;
        let settled = !playing && self.presence < 0.02;
        self.scene_idle = !visible || settled;
        if self.scene_idle {
            return false;
        }
        let interval = 1.0 / self.settings.viz_fps.clamp(5, 60) as f32;
        self.frame_acc += dt;
        if self.frame_acc + 0.004 < interval {
            return false;
        }
        let fdt = self.frame_acc.min(0.25);
        self.frame_acc = 0.0;
        // animation off: the still image needs no frames; only the pause dimming and the
        // level bars follow the sound (the Studio "sound field" keeps its visualizer)
        if !self.settings.scene_animation && st.get_page() != 2 {
            st.set_flash(0.0);
            st.set_scene_dim((1.0 - self.presence) * 0.2);
            if playing && st.get_page() == 0 && !st.get_fullscreen() {
                self.update_levels();
            }
            return false;
        }
        let t0 = Instant::now();
        let view = self.director.view();
        let reduced = self.settings.reduced_motion;
        if playing && !reduced {
            self.scene_t += fdt;
        }
        // personal palette of the world for the abstract visualizer
        if self.current_hue_for != self.current {
            self.current_hue_for = self.current.clone();
            self.viz.set_base_hue(viz::mood_hue(&view.weights));
        }
        let cover_mode = self.living_scene() && self.scene_cover().is_some_and(|c| c.scene.is_some());
        if cover_mode {
            self.update_palette();
        }
        let wind = self.activity_of(&["wind", "blizzard"]);
        if cover_mode {
            let tod = view.tod;
            let night = matches!(tod, TimeOfDay::Night | TimeOfDay::Dusk);
            let moods = &view.weights;
            let fog = 0.18 + 0.25 * (moods[0] + moods[2]).min(1.0) + if tod == TimeOfDay::Dawn { 0.2 } else { 0.0 };
            if playing && !reduced {
                self.mist_shift = (self.mist_shift + fdt * (0.003 + 0.02 * wind)).rem_euclid(1.0);
            }
            let inp = SceneInput {
                dt: fdt,
                rain: self.activity_of(&["rain"]),
                snow: self.activity_of(&["blizzard"]),
                fire: self.activity_of(&["fire", "fire_events"]),
                wind,
                fireflies: if night { self.activity_of(&["insects", "frogs", "nightingales"]) } else { 0.0 },
                pollen: if night {
                    0.0
                } else {
                    self.activity_of(&["insects", "birds", "countryside", "small_animals"]) * 0.7
                },
                thunder: std::mem::take(&mut self.thunder_pending),
                presence: self.presence,
                reduced_motion: reduced,
                mist: fog.min(0.6),
                mist_shift: self.mist_shift,
                sparkle: 0.85,
            };
            let px = self.scene.frame(&inp);
            st.set_scene_particles(Image::from_rgba8_premultiplied(px));
            let t = self.scene_t;
            let (z, cx, cy) = if reduced {
                (1.04, 0.0, 0.0)
            } else {
                (1.07 + 0.02 * (t / 23.0).sin(), (t / 31.0).sin() * 0.6, (t / 41.0).cos() * 0.35)
            };
            st.set_cam_zoom(z);
            st.set_cam_x(cx);
            st.set_cam_y(cy);
            st.set_flash(self.scene.flash);
            let dim = match tod {
                TimeOfDay::Night => 0.32,
                TimeOfDay::Dusk => 0.16,
                TimeOfDay::Dawn => 0.06,
                _ => 0.0,
            };
            st.set_scene_dim(dim + (1.0 - self.presence) * 0.2);
        } else {
            st.set_scene_dim((1.0 - self.presence) * 0.25);
            st.set_flash(0.0);
        }
        // the abstract visualizer: main scene without artwork, and the Studio "sound field"
        if !cover_mode || st.get_page() == 2 {
            let (bands, events, live) = match &self.engine {
                Some(e) => {
                    let t = e.telemetry();
                    (t.bands(), t.events_total.load(Ordering::Relaxed), Some(t))
                }
                None => ([0.0; 3], 0, None),
            };
            let p = |param: Param| live.map_or(0.5, |t| t.param(param));
            let input = viz::VizInput {
                dt: fdt,
                bands,
                brightness: p(Param::Brightness),
                density: p(Param::Density),
                wow: if reduced { 0.0 } else { p(Param::TapeWow) },
                bloom: p(Param::Bloom),
                space: p(Param::Space),
                moods: view.weights.to_vec(),
                events_total: if reduced { 0 } else { events },
                presence: if playing { 1.0 } else { self.presence.max(0.4) },
            };
            st.set_viz(self.viz.frame(&input));
        }
        if playing && st.get_page() == 0 && !st.get_fullscreen() {
            self.update_levels();
        }
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.frame_ms = self.frame_ms * 0.9 + ms * 0.1;
        self.fps_count += 1;
        let el = self.fps_since.elapsed().as_secs_f32();
        if el >= 1.0 {
            self.fps_measured = self.fps_count as f32 / el;
            self.fps_count = 0;
            self.fps_since = Instant::now();
        }
        true
    }

    pub fn load_cover_files(&mut self) {
        // artwork comes from the encrypted core pack (loose files: development only)
        let (res, assets) = (self.resources.clone(), self.assets.clone());
        let art = |rel: String| crate::resources::load_art(&res, &assets, &rel);
        let names: Vec<String> = self.meta.iter().filter_map(|m| m.cover.clone()).collect();
        for n in names {
            if self.cover_files.contains_key(&n) {
                continue;
            }
            let card = art(format!("covers/{n}_card.jpg"));
            let scene = art(format!("covers/{n}.jpg"));
            match (card, scene) {
                (Some(card), Some(scene)) => {
                    self.cover_files.insert(n, Cover { card, scene: Some(scene) });
                }
                _ => {
                    tracing::warn!(cover = %n, "cover not loaded; procedural fallback");
                    self.missing_art += 1;
                }
            }
        }
        // meta entries whose files failed fall back to procedural covers
        let failed: Vec<String> = self
            .meta
            .iter()
            .filter(|m| m.cover.as_ref().is_some_and(|c| !self.cover_files.contains_key(c)))
            .map(|m| m.id.clone())
            .collect();
        for id in failed {
            if let Some(m) = self.meta.iter_mut().find(|m| m.id == id) {
                m.cover = None;
            }
        }
        self.load_cards();
    }

    /// Card art from `covers/cards/` (iridium_worlds_addon): a world or ambient
    /// with `card` gets that image on its card, and as its scene when no live
    /// scene (`cover`) fits it. Composed covers go into `covers` by id, so the
    /// procedural job skips them.
    fn load_cards(&mut self) {
        let (res, assets) = (self.resources.clone(), self.assets.clone());
        let mut cache: HashMap<String, Option<Image>> = HashMap::new();
        let mut card = |name: &str| -> Option<Image> {
            cache
                .entry(name.to_string())
                .or_insert_with(|| match crate::resources::load_art(&res, &assets, &format!("covers/cards/{name}.jpg")) {
                    Some(i) => Some(i),
                    None => {
                        tracing::warn!(card = %name, "card art not loaded; procedural fallback");
                        None
                    }
                })
                .clone()
        };
        let worlds: Vec<(String, String, Option<String>)> =
            self.meta.iter().filter_map(|m| Some((m.id.clone(), m.card.clone()?, m.cover.clone()))).collect();
        let mut failed = 0;
        for (id, c, scene_key) in worlds {
            let Some(img) = card(&c) else {
                failed += 1;
                continue;
            };
            let scene = scene_key.and_then(|k| self.cover_files.get(&k)).and_then(|f| f.scene.clone());
            self.covers.insert(id, Cover { card: img.clone(), scene: Some(scene.unwrap_or(img)) });
        }
        let ambients: Vec<(String, Option<String>, Option<String>)> =
            self.ambients.iter().map(|a| (a.id.clone(), a.cover.clone(), a.scene.clone())).collect();
        for (id, c, scene_key) in ambients {
            let img = c.as_deref().and_then(&mut card);
            let scene = scene_key.and_then(|k| match self.cover_files.get(&k) {
                Some(f) => f.scene.clone(),
                None => crate::resources::load_art(&res, &assets, &format!("covers/{k}.jpg")),
            });
            let (card_img, scene) = match (img, scene) {
                (Some(i), s) => (i.clone(), Some(s.unwrap_or(i))),
                (None, Some(s)) => (s.clone(), Some(s)),
                (None, None) => continue,
            };
            self.covers.insert(crate::ambients::cover_key(&id), Cover { card: card_img, scene });
        }
        self.missing_art += failed;
    }

    /// What full operation needs and is missing or damaged; empty = all fine.
    /// Loose development assets (ssets/primitives.toml) stand in for packs.
    pub fn integrity_problems(&self) -> Vec<String> {
        let s = self.s();
        let mut v: Vec<String> = Vec::new();
        let dev = self.assets.join("primitives.toml").exists();
        let packs = &self.resources.packs;
        if !dev && !packs.iter().any(|i| i.pack.kind == vibe_engine::PackKind::Core) {
            v.push(s.missing_core.into());
        }
        if !dev && !packs.iter().any(|i| i.pack.id == "auextra") {
            v.push(s.missing_auextra.into());
        }
        for (path, err) in &self.resources.errors {
            tracing::warn!(file = %path.display(), %err, "resource pack rejected");
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            v.push(format!("{name} — {}", s.damaged_pack));
        }
        let sounds = self.library.primitives.iter().filter(|p| p.variants.is_empty()).count();
        if sounds > 0 {
            v.push(format!("{}: {sounds}", s.missing_sounds));
        }
        if self.missing_art > 0 {
            v.push(format!("{}: {}", s.missing_art, self.missing_art));
        }
        v
    }

    /// Cover shown on Immersion: the chosen ambient's art while only the ambient
    /// plays (spec://vibe#ambients), otherwise the current world's.
    pub fn scene_cover(&self) -> Option<&Cover> {
        if self.settings.ambient_mode && self.mode_lock == Some(Mode::Synth) {
            if let Some(c) = self.current_ambient().and_then(|a| self.covers.get(&crate::ambients::cover_key(&a.id))) {
                return Some(c);
            }
        }
        self.cover_for(self.current.as_deref().unwrap_or_default())
    }

    /// Sparks take the dominant colours of the cover on screen; computed once per cover.
    fn update_palette(&mut self) {
        let key = match self.ambient_only() {
            Some(a) => crate::ambients::cover_key(&a.id),
            None => self.current.clone().unwrap_or_default(),
        };
        if self.palette_for.as_deref() == Some(key.as_str()) {
            return;
        }
        let colors = self
            .scene_cover()
            .and_then(|c| c.scene.as_ref())
            .and_then(|i| i.to_rgb8())
            .map(|b| {
                let (w, h) = (b.width() as usize, b.height() as usize);
                let bytes: Vec<u8> = b.as_slice().iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                crate::scene::palette_from_rgb(&bytes, w, h)
            })
            .unwrap_or_default();
        tracing::debug!(cover = %key, ?colors, "scene palette");
        self.scene.set_palette(colors);
        self.palette_for = Some(key);
    }

    /// Open the first-run tour (spec://vibe#onboarding) over the main window:
    /// one world scene per slide, taken from the encrypted art.
    pub fn show_onboarding(&self, st: &AppState<'_>) {
        const SLIDE_ART: [&str; 6] = ["forest_sun", "meadow", "aurora", "fireflies", "mist_lake", "night_city"];
        let images: Vec<Image> = SLIDE_ART
            .iter()
            .map(|k| self.cover_files.get(*k).and_then(|c| c.scene.clone()).unwrap_or_default())
            .collect();
        st.set_onboarding_images(ModelRc::new(VecModel::from(images)));
        st.set_onboarding_step(0);
        st.set_onboarding(true);
    }

    /// While only the chosen ambient plays, Immersion names the ambient.
    pub fn ambient_only(&self) -> Option<&crate::ambients::Ambient> {
        (self.settings.ambient_mode && self.mode_lock == Some(Mode::Synth)).then(|| self.current_ambient()).flatten()
    }

    pub fn tags_for_filter(i: i32) -> Option<Tag> {
        usize::try_from(i).ok().and_then(|i| Tag::ALL.get(i).copied())
    }

    pub fn section_for(i: i32) -> Section {
        usize::try_from(i).ok().and_then(|i| Section::ALL.get(i).copied()).unwrap_or_default()
    }
}

impl App {
    /// Write the playback total and the next banner threshold to disk.
    pub fn save_promo_state(&self) {
        if let Err(e) = self.store.save_settings(&self.settings) {
            tracing::warn!(%e, "settings not saved");
        }
    }
}

/// What ▶ on a world card does. spec://vibe#ambients
/// The current world toggles play/pause, except in "ambient only" mode: there
/// the world itself is silent, so ▶ must start it, not resume the ambient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardPlay {
    Toggle,
    Start,
}

pub fn card_play(current: Option<&str>, id: &str, ambient_only: bool) -> CardPlay {
    if current == Some(id) && !ambient_only {
        CardPlay::Toggle
    } else {
        CardPlay::Start
    }
}

#[cfg(test)]
mod tests {
    use super::{
        card_play, promo_due, CardPlay, Promo, Lang, PRODUCTS, PROMO_FIRST_LISTEN_SEC, PROMO_GAP_LISTEN_SEC,
        PROMO_MAX_PER_RUN, PROMO_SLIDE_SEC,
    };

    #[test]
    fn promo_waits_for_an_hour_of_playback_and_is_rare() {
        // not on the first day: nothing before an hour of total playback
        assert!(!promo_due(0.0, PROMO_FIRST_LISTEN_SEC, 0));
        assert!(!promo_due(PROMO_FIRST_LISTEN_SEC - 1.0, PROMO_FIRST_LISTEN_SEC, 0));
        assert!(promo_due(PROMO_FIRST_LISTEN_SEC, PROMO_FIRST_LISTEN_SEC, 0));
        // then only after the long gap of more playback, and capped per run
        let next = PROMO_FIRST_LISTEN_SEC + PROMO_GAP_LISTEN_SEC;
        assert!(!promo_due(next - 1.0, next, 1));
        assert!(promo_due(next, next, 1));
        assert!(!promo_due(1e9, 0.0, PROMO_MAX_PER_RUN));
    }

    #[test]
    fn promo_slides_advance_and_wrap() {
        let mut p = Promo::default();
        p.show();
        assert_eq!(p.slide, 0);
        p.step(PROMO_SLIDE_SEC - 0.5);
        assert_eq!(p.slide, 0);
        p.step(0.5);
        assert_eq!(p.slide, 1);
        // a manual jump restarts the slide timer
        p.step(PROMO_SLIDE_SEC - 1.0);
        p.go(3);
        p.step(PROMO_SLIDE_SEC - 1.0);
        assert_eq!(p.slide, 3);
        p.step(1.0);
        assert_eq!(p.slide, 0);
        p.go(PRODUCTS.len() + 2);
        assert_eq!(p.slide, 2);
    }

    #[test]
    fn product_links_are_https_and_follow_the_language() {
        for p in &PRODUCTS {
            for lang in [Lang::En, Lang::Ru] {
                assert!(p.site(lang).starts_with("https://"));
                assert!(p.video(lang).is_none_or(|v| v.starts_with("https://") && v.ends_with(".mp4")));
            }
        }
        assert!(PRODUCTS[2].site(Lang::Ru).ends_with("/ru") && PRODUCTS[2].site(Lang::En).ends_with("/en"));
        assert!(PRODUCTS[1].video(Lang::Ru).is_some_and(|v| v.ends_with("_ru.mp4")));
    }

    #[test]
    fn promo_cannot_be_closed_at_once() {
        let mut p = Promo::default();
        assert!(!p.close());
        p.show();
        assert!(p.visible && p.shown == 1 && p.lock_left() == 5);
        p.step(-3.0);
        assert_eq!(p.lock_left(), 5);
        p.step(3.0);
        assert!(!p.close() && p.visible && p.lock_left() == 2);
        p.step(2.0);
        assert!(p.close() && !p.visible);
        p.show();
        p.engaged();
        assert!(!p.visible && p.shown == 2);
    }

    #[test]
    fn card_play_starts_the_world_while_only_the_ambient_plays() {
        assert_eq!(card_play(Some("rain"), "rain", false), CardPlay::Toggle);
        assert_eq!(card_play(Some("rain"), "rain", true), CardPlay::Start);
        assert_eq!(card_play(Some("rain"), "sea", false), CardPlay::Start);
        assert_eq!(card_play(None, "sea", false), CardPlay::Start);
    }
}
