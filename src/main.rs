//! iridium — standalone GUI (Slint) on top of `vibe-engine`.
//! spec://vibe#gui-redesign: one main window (Immersion / Worlds / Studio /
//! Settings) + a compact player window, both rendering the single `App`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ambients;
mod app;
mod resources;
mod scene;
mod single;
mod schedule;
mod shots;
mod state;
mod store;
mod strings;
mod sun;
mod tray;
#[cfg(target_os = "macos")]
mod reopen;
mod viz;
mod worlds;

use app::{App, Dialog, Pending, FPS, LAST_SESSION, SLEEP_MINUTES, TOD, USER_PRESETS};
use slint::winit_030::{winit::window::WindowButtons, winit::window::WindowLevel, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, SharedString, Timer, TimerMode};
use state::{SessionClock, Transport};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use store::Store;
use vibe_engine::i18n::Lang;
use vibe_engine::{builtin_moods, Bus, Command, Director, Engine, Mode, Param};
use worlds::Origin;

slint::include_modules!();

pub struct Windows {
    pub main: MainWindow,
    pub mini: MiniWindow,
}

fn select_language(lang: Lang) {
    let key = if lang == Lang::Ru { "ru" } else { "" };
    match slint::select_bundled_translation(key) {
        Ok(()) => tracing::info!(lang = key, "ui translation selected"),
        Err(e) => tracing::warn!(%e, "translation not selected"),
    }
}

fn show_main(app: &mut App, w: &Windows) {
    if let Err(e) = w.main.show() {
        tracing::warn!(%e, "show main window");
    }
    w.main.window().set_minimized(false);
    // no maximize (user request): large view = full screen mode
    w.main.window().with_winit_window(|ww| ww.set_enabled_buttons(WindowButtons::CLOSE | WindowButtons::MINIMIZE));
    app.main_visible = true;
}

fn hide_main(app: &mut App, w: &Windows) {
    if app.fullscreen {
        set_fullscreen(app, w, false);
    }
    if let Err(e) = w.main.hide() {
        tracing::warn!(%e, "hide main window");
    }
    app.main_visible = false;
}

fn set_fullscreen(app: &mut App, w: &Windows, on: bool) {
    app.fullscreen = on;
    app.pointer_at = Instant::now();
    if on {
        w.main.global::<AppState>().set_page(0);
    }
    w.main.window().set_fullscreen(on);
    w.main.global::<AppState>().set_fullscreen(on);
}

fn apply_mini_level(app: &App, w: &Windows) {
    let level = if app.settings.mini_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
    w.mini.window().with_winit_window(|ww| ww.set_window_level(level));
}

fn open_mini(app: &mut App, w: &Windows) {
    if let Err(e) = w.mini.show() {
        tracing::warn!(%e, "show compact player");
        return;
    }
    app.mini_visible = true;
    apply_mini_level(app, w);
    app.sync_mini(&w.mini.global::<AppState>());
    hide_main(app, w);
}

fn restore_main(app: &mut App, w: &Windows) {
    let _ = w.mini.hide();
    app.mini_visible = false;
    show_main(app, w);
}

/// Main window title (also how a second launch finds the running copy).
pub const WINDOW_TITLE: &str = "iridium — by DuoHuman";

fn navigate(app: &mut App, w: &Windows, page: i32) {
    let st = w.main.global::<AppState>();
    if app.fullscreen && page != 0 {
        set_fullscreen(app, w, false);
    }
    if page == 3 {
        app.refresh_devices(&st);
    }
    st.set_page(page.clamp(0, 3));
    app.sync(&st);
    w.main.invoke_refocus();
}

/// Opens a URL or a folder with the system handler.
const OPENER: &str = if cfg!(target_os = "macos") { "open" } else { "explorer" };

/// DuoHuman AI products page in the default browser.
fn open_products(lang: Lang) {
    open_url(app::products_url(lang));
}

fn open_url(url: &str) {
    if let Err(e) = std::process::Command::new(OPENER).arg(url).spawn() {
        tracing::warn!(%e, url, "open url");
    }
}

fn open_dialog(app: &mut App, w: &Windows, d: Dialog) {
    app.dialog = Some(d);
    app.show_dialog(&w.main.global::<AppState>());
}

fn close_dialog(app: &mut App, w: &Windows) {
    app.dialog = None;
    w.main.global::<AppState>().set_dialog(0);
    w.main.invoke_refocus();
}

/// Request to switch worlds, honouring a dirty Studio draft.
fn request(app: &mut App, w: &Windows, p: Pending) {
    if app.guard(p.clone()) {
        app.run_pending(p);
        after_world_change(app, w);
    } else {
        app.show_dialog(&w.main.global::<AppState>());
    }
}

/// A world was picked in the catalog: ask "world + ambient or world only"
/// (or use the remembered answer), then switch. spec://vibe#ambients
fn request_world(app: &mut App, w: &Windows, p: Pending) {
    if app.settings.ask_world_ambient {
        app.dialog = Some(Dialog::WorldAmbient(p));
        app.show_dialog(&w.main.global::<AppState>());
    } else {
        let with = app.settings.world_with_ambient;
        app.set_world_ambient(with);
        request(app, w, p);
    }
}

fn after_world_change(app: &mut App, w: &Windows) {
    app.refresh_worlds();
    app.refresh_tray_worlds();
    app.sync(&w.main.global::<AppState>());
}

fn dialog_answer(app: &mut App, w: &Windows, choice: i32, text: SharedString) {
    let st = w.main.global::<AppState>();
    let Some(d) = app.dialog.clone() else { return close_dialog(app, w) };
    if choice == 2 {
        return close_dialog(app, w);
    }
    match d {
        Dialog::DirtyLeave(then) => {
            if choice == 1 {
                // keep the draft as a copy, then switch
                let base = app
                    .draft
                    .as_ref()
                    .map(|d| app.world_name(&d.base_id))
                    .unwrap_or_else(|| app.s().unsaved_world.into());
                let name = app.copy_name(&base);
                match app.save_world(&name, None) {
                    Ok(n) => {
                        let msg = format!("{}: {n}", app.s().saved);
                        app.toast(msg);
                    }
                    Err(e) => {
                        st.set_dialog_error(e.into());
                        return;
                    }
                }
            }
            close_dialog(app, w);
            app.run_pending(then);
            after_world_change(app, w);
        }
        Dialog::ResetDraft => {
            if let Some(id) = app.draft.as_ref().map(|d| d.base_id.clone()) {
                if let Some((p, _)) = app.find(&id).cloned() {
                    let p = app.effective(&p);
                    let morph = if app.transport == Transport::Playing { 1.5 } else { 0.0 };
                    let c = app.director.apply(&p, morph);
                    app.send(c);
                    app.set_draft_base(&id);
                }
            }
            close_dialog(app, w);
        }
        Dialog::Save => {
            let overwrite = if choice == 1 { app.draft.as_ref().map(|d| d.base_id.clone()) } else { None };
            match app.save_world(&text, overwrite) {
                Ok(n) => {
                    let msg = format!("{}: {n}", app.s().saved);
                    app.toast(msg);
                    close_dialog(app, w);
                    after_world_change(app, w);
                }
                Err(e) => st.set_dialog_error(e.into()),
            }
        }
        Dialog::Rename(id) => match app.rename(&id, &text) {
            Ok(()) => {
                close_dialog(app, w);
                after_world_change(app, w);
            }
            Err(e) => st.set_dialog_error(e.into()),
        },
        Dialog::WorldAmbient(then) => {
            close_dialog(app, w);
            app.set_world_ambient(choice == 0);
            request(app, w, then);
        }
        Dialog::Integrity(_) => {
            close_dialog(app, w);
            // "Check for updates": the Resources panel in Settings
            navigate(app, w, 3);
            if !app.settings.resource_url.trim().is_empty() {
                app.check_updates();
            }
        }
        Dialog::Delete(id) => {
            match app.delete(&id) {
                Ok(()) => {
                    let msg = app.s().deleted.to_string();
                    app.toast(msg);
                }
                Err(e) => app.toast(e),
            }
            close_dialog(app, w);
            after_world_change(app, w);
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let args: Vec<String> = std::env::args().collect();
    let shot_dir = args.iter().position(|a| a == "--shot").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    let autostarted = args.iter().any(|a| a == schedule::AUTOSTART_ARG);
    // screenshots / benchmarks run beside the user's copy and never alert
    let dev_mode = args.iter().any(|a| a == "--shot" || a == "--bench");

    let assets = store::assets_dir();
    let store = Store::new(store::data_dir());
    let settings = store.load_settings();
    let lang = settings
        .lang
        .as_deref()
        .and_then(Lang::from_key)
        .unwrap_or_else(|| Lang::from_locale(&sys_locale::get_locale().unwrap_or_default()));

    // one running copy (spec://vibe#single-instance): a second launch focuses the first
    let _instance = if dev_mode {
        None
    } else {
        match single::acquire() {
            Some(g) => Some(g),
            None => {
                tracing::info!("iridium already running; second copy exits");
                if !single::focus_existing(WINDOW_TITLE) {
                    let s = strings::get(lang);
                    single::message(s.already_running_title, s.already_running_text);
                }
                return Ok(());
            }
        }
    };

    // core sounds: downloaded packs → bundled assets/*.irdpak → loose assets/sounds
    // (spec://vibe#resource-packs); folder packs (AuExtra) load in the background
    let resources::BaseLoad { library, resources: res_set } = resources::load_base(&assets, &store::data_dir());
    let loaded: usize = library.primitives.iter().map(|p| p.variants.len()).sum();
    let primitive_categories = library.primitives.iter().map(|p| p.category).collect();
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let director = Director::new(builtin_moods(), &library, seed);
    let _ = std::fs::create_dir_all(store::default_user_sound_dir());
    let engine = match Engine::start_with(library.clone(), seed, settings.audio_device.clone()) {
        Ok(e) => Some(e),
        Err(e) => {
            tracing::error!(%e, "audio engine failed to start");
            None
        }
    };

    let mut presets: Vec<(vibe_engine::Preset, Origin)> =
        match resources::asset_text(&res_set, &assets, "presets.toml").map(|t| vibe_engine::PresetFile::parse(&t)) {
            Some(Ok(f)) => f.presets,
            Some(Err(e)) => {
                tracing::warn!(%e, "presets not loaded");
                Vec::new()
            }
            None => Vec::new(),
        }
        .into_iter()
        .map(|p| (p, Origin::Builtin))
        .collect();
    let user: Vec<(vibe_engine::Preset, Origin)> =
        store.load_presets(USER_PRESETS).into_iter().map(|p| (p, Origin::User)).collect();
    presets.splice(0..0, user);

    let w = Rc::new(Windows { main: MainWindow::new()?, mini: MiniWindow::new()? });
    select_language(lang);
    let mut visualizer = viz::Visualizer::new(seed as u32);
    visualizer.style = settings.viz_style.as_deref().and_then(viz::Style::from_key).unwrap_or_default();
    let mode_lock = settings.mode_lock.as_deref().and_then(Mode::from_key);
    let tray_modes: Vec<String> = std::iter::once(strings::get(lang).mode_auto.to_string())
        .chain(Mode::ALL.iter().map(|m| vibe_engine::i18n::mode(*m, lang).to_string()))
        .collect();
    let tray = if shot_dir.is_some() {
        None
    } else {
        match tray::Tray::new(strings::get(lang), &tray_modes) {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::warn!(%e, "tray icon unavailable");
                None
            }
        }
    };
    let meta = match resources::asset_text(&res_set, &assets, "worlds.toml").map(|t| worlds::parse_meta(&t)) {
        Some(Ok(v)) => v,
        other => {
            tracing::warn!(err = ?other.and_then(|r| r.err()), "worlds.toml not loaded; tags are derived");
            Vec::new()
        }
    };
    let packs_text = resources::asset_text(&res_set, &assets, "packs.toml").unwrap_or_default();
    let packs_hash = <sha2::Sha256 as sha2::Digest>::digest(packs_text.as_bytes())
        .iter()
        .take(8)
        .map(|x| format!("{x:02x}"))
        .collect::<String>();
    let packs = match vibe_engine::PackFile::parse(&packs_text) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!(%e, "packs.toml not loaded");
            None
        }
    };

    let app = Rc::new(RefCell::new(App {
        engine,
        director,
        presets,
        hidden_presets: Vec::new(),
        current: None,
        lang,
        transport: Transport::Stopped,
        clock: SessionClock::default(),
        mode_lock,
        settings,
        store,
        primitive_categories,
        loaded,
        viz: visualizer,
        scene: scene::Scene::new(seed as u32 ^ 0x5eed),
        tray,
        library: library.clone(),
        base_library: library,
        seed,
        engine_retry: Instant::now(),
        fade: None,
        fade_gain: 1.0,
        sleep_deadline: None,
        sleep_minutes: 0,
        start_daily: schedule::Daily::default(),
        stop_daily: schedule::Daily::default(),
        clock_check: Instant::now() - Duration::from_secs(5),
        device_list: Vec::new(),
        user_loading: None,
        user_sig: 0,
        user_check: Instant::now(),
        user_stats: None,
        packs,
        resources: res_set,
        updater: resources::Updater::default(),
        base_changed: false,
        packs_hash,
        res_model: Rc::default(),
        assets: assets.clone(),
        meta,
        entries: Vec::new(),
        filter: worlds::Filter::default(),
        covers: HashMap::new(),
        cover_files: HashMap::new(),
        cover_jobs: None,
        draft: None,
        muted: false,
        studio_touched: false,
        restore_preset: None,
        silent: false,
        fullscreen: false,
        pointer_at: Instant::now(),
        main_visible: false,
        mini_visible: false,
        dialog: None,
        toast: None,
        events: Default::default(),
        events_seen: None,
        thunder_pending: false,
        levels: Default::default(),
        radar_axis: None,
        sound_filter: String::new(),
        scene_t: 0.0,
        mist_shift: 0.0,
        presence: 0.0,
        frame_acc: 0.0,
        frame_ms: 0.0,
        fps_measured: 0.0,
        fps_count: 0,
        fps_since: Instant::now(),
        scene_idle: true,
        current_hue_for: None,
        worlds_model: Rc::default(),
        mood_rows: Rc::default(),
        ambient_rows: Rc::default(),
        voice_rows: Rc::default(),
        space_rows: Rc::default(),
        expert_rows: Rc::default(),
        sound_rows: Rc::default(),
        event_rows: Rc::default(),
        level_model: Rc::default(),
        radar_model: Rc::default(),
        space_model: Rc::default(),
        diag_model: Rc::default(),
        chips_model: Rc::default(),
        ambients: ambients::builtin(),
        ambients_model: Rc::default(),
        missing_art: 0,
        palette_for: None,
        promo: app::Promo::default(),
    }));

    // ── initial state: last session (if enabled) → last world → "rainy_night" ──
    {
        let mut guard = app.borrow_mut();
        let a: &mut App = &mut guard;
        a.load_cover_files();
        a.update_preset_availability();
        // the remembered world may be pack-gated: hidden until the user sounds load
        let any =
            |a: &App, id: &str| a.presets.iter().chain(a.hidden_presets.iter()).find(|(p, _)| p.id == id).cloned();
        a.refresh_worlds();
        a.refresh_ambients();
        let remembered = a
            .settings
            .last_preset_id
            .clone()
            .filter(|id| any(a, id).is_some());
        let start_id = remembered
            .or_else(|| a.find("rainy_night").map(|(p, _)| p.id.clone()))
            .or_else(|| a.presets.first().map(|(p, _)| p.id.clone()));
        if let Some((p, _)) = start_id.as_deref().and_then(|id| any(a, id)) {
            a.current = Some(p.id.clone());
            let ep = a.effective(&p);
            let c = a.director.apply(&ep, 0.0);
            a.send(c);
            a.draft = Some(state::Draft { base_id: p.id.clone(), base: a.director.resolve(&ep) });
        }
        if a.settings.restore_session && a.current.is_some() {
            // the last session may hold unsaved edits of that world → shows as a draft
            if let Some(last) = a.store.load_presets(LAST_SESSION).into_iter().next() {
                let p = a.effective(&last);
                let c = a.director.apply(&p, 0.0);
                a.send(c);
                // applied again after the user packs load (pack categories)
                a.restore_preset = Some(last);
            }
        }
        let lv = vec![
            Command::SetLevel { bus: Bus::Synth, value: a.settings.synth_level },
            Command::SetLevel { bus: Bus::Samples, value: a.settings.samples_level },
        ];
        a.send(lv);
        a.apply_auto();
        // start playing unless started with Windows and told not to (or in screenshot mode)
        if !autostarted || a.settings.autostart_play {
            a.transport = Transport::Paused;
            a.play();
        } else {
            a.send_master();
        }
        a.start_user_load();
        a.start_cover_jobs();

        let st = w.main.global::<AppState>();
        st.set_worlds(ModelRc::from(a.worlds_model.clone()));
        st.set_ambients(ModelRc::from(a.ambients_model.clone()));
        st.set_mood_rows(ModelRc::from(a.mood_rows.clone()));
        st.set_ambient_rows(ModelRc::from(a.ambient_rows.clone()));
        st.set_voice_rows(ModelRc::from(a.voice_rows.clone()));
        st.set_space_rows(ModelRc::from(a.space_rows.clone()));
        st.set_expert_rows(ModelRc::from(a.expert_rows.clone()));
        st.set_sound_rows(ModelRc::from(a.sound_rows.clone()));
        st.set_events(ModelRc::from(a.event_rows.clone()));
        st.set_level_history(ModelRc::from(a.level_model.clone()));
        st.set_radar_points(ModelRc::from(a.radar_model.clone()));
        st.set_space_points(ModelRc::from(a.space_model.clone()));
        st.set_diagnostics(ModelRc::from(a.diag_model.clone()));
        st.set_world_chips(ModelRc::from(a.chips_model.clone()));
        st.set_res_packs(ModelRc::from(a.res_model.clone()));
        if a.settings.resource_auto_check && !a.settings.resource_url.trim().is_empty() {
            a.check_updates();
        }
        a.refresh_static(&st);
        a.refresh_settings_fields(&st);
        a.sync(&st);
        // files needed for full operation: alert and ask to update / reinstall (spec://vibe#integrity)
        let problems = a.integrity_problems();
        if !problems.is_empty() {
            tracing::warn!(?problems, "integrity check failed");
            if !dev_mode {
                a.dialog = Some(app::Dialog::Integrity(problems.iter().map(|p| format!("• {p}")).collect::<Vec<_>>().join("\n")));
                a.show_dialog(&st);
            }
        }
        // first run: the tour (after the integrity alert, which stays underneath)
        if !a.settings.onboarding_done && !dev_mode {
            a.show_onboarding(&st);
        }
        let mini = w.mini.global::<AppState>();
        mini.set_mode_names(app::string_model(a.mode_names()));
        a.sync_mini(&mini);
    }

    macro_rules! with_app {
        (|$a:ident, $w:ident $(, $arg:ident : $t:ty)*| $body:block) => {{
            let app = app.clone();
            let win = w.clone();
            move |$($arg: $t),*| {
                let Ok(mut guard) = app.try_borrow_mut() else { return };
                let $a: &mut App = &mut guard;
                let $w: &Windows = &win;
                $body
            }
        }};
    }

    // Callbacks are wired on both windows' AppState: the mini player shares them.
    for which in 0..2 {
        let st = if which == 0 { w.main.global::<AppState>() } else { w.mini.global::<AppState>() };
        st.on_play_pause(with_app!(|a, w| {
            a.play_pause();
            a.sync(&w.main.global::<AppState>());
            a.sync_mini(&w.mini.global::<AppState>());
        }));
        st.on_stop(with_app!(|a, w| {
            a.stop();
            a.sync(&w.main.global::<AppState>());
            a.sync_mini(&w.mini.global::<AppState>());
        }));
        st.on_master_changed(with_app!(|a, w, v: f32| {
            a.settings.master = v.clamp(0.0, 1.0);
            a.send_master();
            w.main.global::<AppState>().set_master(a.settings.master);
            w.mini.global::<AppState>().set_master(a.settings.master);
        }));
        st.on_mute_toggled(with_app!(|a, w| {
            let m = !a.muted;
            a.set_mute(m);
            w.main.global::<AppState>().set_muted(m);
            w.mini.global::<AppState>().set_muted(m);
        }));
        st.on_restore_main(with_app!(|a, w| {
            restore_main(a, w);
        }));
        st.on_close_mini(with_app!(|a, w| {
            restore_main(a, w);
        }));
        st.on_mini_on_top_changed(with_app!(|a, w, on: bool| {
            a.settings.mini_on_top = on;
            apply_mini_level(a, w);
            w.mini.global::<AppState>().set_mini_on_top(on);
            w.main.global::<AppState>().set_mini_on_top(on);
        }));
    }

    let st = w.main.global::<AppState>();
    st.on_navigate(with_app!(|a, w, page: i32| {
        navigate(a, w, page);
    }));
    st.on_mode_selected(with_app!(|a, _w, i: i32| {
        a.set_mode_index(i.max(0) as usize);
    }));
    st.on_variety_changed(with_app!(|a, _w, v: f32| {
        let c = a.director.set_variety(v);
        a.send(c);
    }));
    st.on_toggle_fullscreen(with_app!(|a, w| {
        let on = !a.fullscreen;
        set_fullscreen(a, w, on);
    }));
    st.on_open_mini(with_app!(|a, w| {
        open_mini(a, w);
    }));
    st.on_pointer_activity(with_app!(|a, w| {
        if a.pointer_at.elapsed() > Duration::from_millis(250) {
            a.pointer_at = Instant::now();
            w.main.global::<AppState>().set_controls_visible(true);
        }
    }));

    // ── worlds ──
    st.on_world_clicked(with_app!(|a, w, id: SharedString| {
        // the current world again: nothing to do, unless only the ambient plays
        if a.current.as_deref() == Some(id.as_str()) && !a.settings.ambient_mode {
            return;
        }
        request_world(a, w, Pending::Apply { id: id.to_string(), play: false });
    }));
    st.on_ambient_clicked(with_app!(|a, w, id: SharedString| {
        // "" = the world's own ambient. Picking one switches to "ambient only".
        let id = (!id.is_empty()).then(|| id.to_string());
        if id == a.settings.ambient_id && a.settings.ambient_mode {
            return;
        }
        request(a, w, Pending::Ambient(id));
    }));
    st.on_world_play(with_app!(|a, w, id: SharedString| {
        if app::card_play(a.current.as_deref(), &id, a.settings.ambient_mode) == app::CardPlay::Toggle {
            a.play_pause();
            after_world_change(a, w);
        } else {
            request_world(a, w, Pending::Apply { id: id.to_string(), play: true });
        }
    }));
    st.on_world_favorite(with_app!(|a, _w, id: SharedString| {
        a.settings.toggle_favorite(&id);
        a.refresh_worlds();
    }));
    st.on_world_studio(with_app!(|a, w, id: SharedString| {
        if !id.is_empty() && a.current.as_deref() != Some(id.as_str()) {
            request(a, w, Pending::Apply { id: id.to_string(), play: false });
        }
        navigate(a, w, 2);
    }));
    st.on_world_duplicate(with_app!(|a, w, id: SharedString| {
        match a.duplicate(&id) {
            Ok(()) => {
                let m = a.s().duplicated.to_string();
                a.toast(m);
            }
            Err(e) => a.toast(e),
        }
        after_world_change(a, w);
    }));
    st.on_world_rename(with_app!(|a, w, id: SharedString| {
        open_dialog(a, w, Dialog::Rename(id.to_string()));
    }));
    st.on_world_delete(with_app!(|a, w, id: SharedString| {
        open_dialog(a, w, Dialog::Delete(id.to_string()));
    }));
    st.on_create_world(with_app!(|a, w| {
        if a.current.is_none() {
            if let Some(id) =
                a.presets.iter().find(|(p, _)| p.id == "focus").or(a.presets.first()).map(|(p, _)| p.id.clone())
            {
                request(a, w, Pending::Apply { id, play: false });
            }
        }
        w.main.global::<AppState>().set_studio_tab(0);
        navigate(a, w, 2);
    }));
    st.on_section_picked(with_app!(|a, w, i: i32| {
        a.filter.section = App::section_for(i);
        w.main.global::<AppState>().set_section(i);
        a.refresh_worlds();
        set_count(a, w);
    }));
    st.on_tag_picked(with_app!(|a, w, i: i32| {
        a.filter.tag = App::tags_for_filter(i);
        w.main.global::<AppState>().set_tag(if a.filter.tag.is_some() { i } else { -1 });
        a.refresh_worlds();
        set_count(a, w);
    }));
    st.on_query_changed(with_app!(|a, w, q: SharedString| {
        a.filter.query = q.to_string();
        a.refresh_worlds();
        set_count(a, w);
    }));

    // ── studio ──
    st.on_studio_reset(with_app!(|a, w| {
        if a.draft_dirty() {
            open_dialog(a, w, Dialog::ResetDraft);
        }
    }));
    st.on_studio_save(with_app!(|a, w| {
        open_dialog(a, w, Dialog::Save);
    }));
    st.on_mood_changed(with_app!(|a, _w, i: i32, v: f32| {
        let c = a.director.set_mood_weight(i.max(0) as usize, v);
        a.send(c);
        a.touch();
    }));
    st.on_radar_drag(with_app!(|a, w, x: f32, y: f32, phase: i32| {
        a.radar_drag(x, y, phase);
        let (path, pts) = a.radar();
        w.main.global::<AppState>().set_radar_path(path.into());
        a.radar_model.set_vec(pts);
    }));
    st.on_param_changed(with_app!(|a, _w, i: i32, v: f32| {
        if let Some(p) = Param::ALL.get(i.max(0) as usize) {
            let c = a.director.set_param(*p, Some(v));
            a.send(c);
            a.touch();
        }
    }));
    st.on_param_reset(with_app!(|a, _w, i: i32| {
        if let Some(p) = Param::ALL.get(i.max(0) as usize) {
            let c = a.director.set_param(*p, None);
            a.send(c);
            a.touch();
        }
    }));
    st.on_activity_changed(with_app!(|a, _w, i: i32, v: f32| {
        let c = a.director.set_activity(i.max(0) as usize, v);
        a.send(c);
        a.touch();
    }));
    st.on_sound_filter_changed(with_app!(|a, w, q: SharedString| {
        a.sound_filter = q.to_string();
        a.sync(&w.main.global::<AppState>());
    }));
    st.on_tod_selected(with_app!(|a, _w, i: i32| {
        // picking a time of day by hand switches the clock mode off
        a.settings.tod_auto = false;
        if let Some(t) = TOD.get(i.max(0) as usize) {
            let c = a.director.set_time_of_day(*t);
            a.send(c);
            a.touch();
        }
    }));
    st.on_distance_changed(with_app!(|a, _w, n: f32, f: f32| {
        let c = a.director.set_distance(n, f);
        a.send(c);
        a.touch();
    }));
    st.on_animate_changed(with_app!(|a, _w, d: f32, r: f32| {
        let c = a.director.set_animate(d, r);
        a.send(c);
        a.touch();
    }));
    st.on_synth_level_changed(with_app!(|a, _w, v: f32| {
        a.settings.synth_level = v;
        a.send(vec![Command::SetLevel { bus: Bus::Synth, value: v }]);
    }));
    st.on_samples_level_changed(with_app!(|a, _w, v: f32| {
        a.settings.samples_level = v;
        a.send(vec![Command::SetLevel { bus: Bus::Samples, value: v }]);
    }));
    st.on_auto_changed(with_app!(|a, _w, on: bool| {
        a.settings.auto_on = on;
        a.apply_auto();
    }));
    st.on_auto_min_changed(with_app!(|a, _w, v: f32| {
        a.settings.auto_min = v.max(0.5);
        a.apply_auto();
    }));
    st.on_morph_changed(with_app!(|a, _w, v: f32| {
        a.settings.morph_sec = v.max(0.0);
        a.apply_auto();
    }));
    st.on_generate(with_app!(|a, w| {
        request(a, w, Pending::Generate);
    }));

    // ── settings ──
    st.on_lang_selected(with_app!(|a, w, i: i32| {
        a.lang = if i == 1 { Lang::Ru } else { Lang::En };
        a.settings.lang = Some(a.lang.key().to_string());
        select_language(a.lang);
        let st = w.main.global::<AppState>();
        a.refresh_static(&st);
        a.sync(&st);
        set_count(a, w);
        let mini = w.mini.global::<AppState>();
        a.sync_mini(&mini);
    }));
    st.on_style_selected(with_app!(|a, _w, i: i32| {
        if i <= 0 {
            a.settings.viz_style = Some("scene".into());
        } else if let Some(s) = viz::Style::ALL.get(i as usize - 1) {
            a.viz.style = *s;
            a.settings.viz_style = Some(s.key().to_string());
        }
        a.frame_acc = 1.0;
    }));
    st.on_fps_selected(with_app!(|a, _w, i: i32| {
        a.settings.viz_fps = FPS.get(i.max(0) as usize).copied().unwrap_or(30);
    }));
    st.on_reduced_motion_changed(with_app!(|a, _w, on: bool| {
        a.settings.reduced_motion = on;
    }));
    st.on_animation_toggled(with_app!(|a, w| {
        a.settings.scene_animation = !a.settings.scene_animation;
        a.frame_acc = 1.0; // next tick draws a fresh frame when turning it back on
        a.sync(&w.main.global::<AppState>());
    }));
    st.on_close_to_tray_changed(with_app!(|a, _w, on: bool| {
        a.settings.close_to_tray = on;
    }));
    st.on_restore_session_changed(with_app!(|a, _w, on: bool| {
        a.settings.restore_session = on;
    }));
    st.on_ask_world_ambient_changed(with_app!(|a, _w, on: bool| {
        a.settings.ask_world_ambient = on;
    }));
    st.on_device_picked(with_app!(|a, w, i: i32| {
        let pick = if i <= 0 { None } else { a.device_list.get(i as usize - 1).cloned() };
        tracing::info!(device = ?pick, "audio device picked");
        a.settings.audio_device = pick.clone();
        let reopened = a.engine.as_mut().is_some_and(|e| e.set_preferred(pick));
        if reopened {
            a.resync_engine();
        }
        a.refresh_devices(&w.main.global::<AppState>());
    }));
    st.on_tod_auto_changed(with_app!(|a, _w, on: bool| {
        a.settings.tod_auto = on;
        if on {
            let tod = a.clock_tod();
            let c = a.director.force_time_of_day(tod);
            a.send(c);
        }
        a.apply_auto();
    }));
    st.on_location_changed(with_app!(|a, _w, lat: SharedString, lon: SharedString, shift: SharedString| {
        let num = |s: &SharedString| s.trim().replace(',', ".").parse::<f64>().ok();
        if let Some(v) = num(&lat).filter(|v| (-90.0..=90.0).contains(v)) {
            a.settings.lat = Some(v);
        }
        if let Some(v) = num(&lon).filter(|v| (-180.0..=180.0).contains(v)) {
            a.settings.lon = Some(v);
        }
        if let Some(v) = num(&shift).filter(|v| (-240.0..=240.0).contains(v)) {
            a.settings.sun_shift_min = v;
        }
    }));
    st.on_schedule_changed(with_app!(|a, w| {
        let st = w.main.global::<AppState>();
        a.settings.start_on = st.get_start_on();
        a.settings.stop_on = st.get_stop_on();
        if schedule::parse_hm(&st.get_start_time()).is_some() {
            a.settings.start_time = st.get_start_time().to_string();
        }
        if schedule::parse_hm(&st.get_stop_time()).is_some() {
            a.settings.stop_time = st.get_stop_time().to_string();
        }
        let act =
            schedule::StopAction::ALL.get(st.get_stop_action_index().max(0) as usize).copied().unwrap_or_default();
        a.settings.stop_action = Some(act.key().to_string());
    }));
    st.on_sleep_picked(with_app!(|a, _w, i: i32| {
        a.set_sleep_timer(SLEEP_MINUTES.get(i.max(0) as usize).copied().unwrap_or(0));
    }));
    st.on_autostart_changed(with_app!(|a, _w, on: bool, play: bool| {
        a.settings.autostart_play = play;
        match schedule::set_autostart(on) {
            Ok(()) => a.settings.autostart = on,
            Err(e) => {
                tracing::warn!(%e, "autostart");
                let msg = format!("{}: {e}", a.s().autostart_failed);
                a.toast(msg);
            }
        }
    }));
    st.on_user_dirs_apply(with_app!(|a, _w, text: SharedString| {
        a.settings.user_sound_dirs = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        a.user_sig = 0;
        a.start_user_load();
    }));
    st.on_open_user_folder(with_app!(|a, _w| {
        let dir = a.user_roots().into_iter().next().unwrap_or_else(store::default_user_sound_dir);
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = std::process::Command::new(OPENER).arg(&dir).spawn() {
            tracing::warn!(%e, "open folder");
        }
    }));
    st.on_res_url_changed(with_app!(|a, _w, url: SharedString| {
        a.settings.resource_url = url.trim().to_string();
    }));
    st.on_res_check(with_app!(|a, w| {
        a.check_updates();
        a.sync(&w.main.global::<AppState>());
    }));
    st.on_res_download(with_app!(|a, w| {
        a.download_updates();
        a.sync(&w.main.global::<AppState>());
    }));
    st.on_res_auto_check_changed(with_app!(|a, _w, on: bool| {
        a.settings.resource_auto_check = on;
    }));
    st.on_user_cache_changed(with_app!(|a, _w, on: bool| {
        a.settings.user_cache = on;
        if on {
            // write the cache now (the next load would otherwise decode again later)
            a.user_sig = 0;
            a.start_user_load();
        } else {
            a.clear_user_cache();
        }
    }));
    st.on_open_data_folder(with_app!(|_a, _w| {
        let dir = store::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = std::process::Command::new(OPENER).arg(&dir).spawn() {
            tracing::warn!(%e, "open data folder");
        }
    }));
    st.on_onboarding_done(with_app!(|a, w| {
        a.settings.onboarding_done = true;
        if let Err(e) = a.store.save_settings(&a.settings) {
            tracing::warn!(%e, "save settings");
        }
        w.main.global::<AppState>().set_onboarding(false);
        w.main.invoke_refocus();
    }));
    st.on_onboarding_show(with_app!(|a, w| {
        a.show_onboarding(&w.main.global::<AppState>());
    }));
    st.on_open_website(|| {
        if let Err(e) = std::process::Command::new(OPENER).arg("https://duohuman.ai").spawn() {
            tracing::warn!(%e, "open website");
        }
    });
    st.on_promo_open(with_app!(|a, w| {
        if let Some(p) = app::PRODUCTS.get(a.promo.slide) {
            open_url(p.site(a.lang));
        }
        a.promo.engaged();
        a.save_promo_state();
        w.main.global::<AppState>().set_promo_visible(false);
    }));
    st.on_promo_video(with_app!(|a, w| {
        if let Some(v) = app::PRODUCTS.get(a.promo.slide).and_then(|p| p.video(a.lang)) {
            open_url(v);
        }
        a.promo.engaged();
        a.save_promo_state();
        w.main.global::<AppState>().set_promo_visible(false);
    }));
    st.on_promo_go(with_app!(|a, w, i: i32| {
        a.promo.go(usize::try_from(i).unwrap_or(0));
        w.main.global::<AppState>().set_promo_slide(i32::try_from(a.promo.slide).unwrap_or(0));
    }));
    st.on_promo_dismiss(with_app!(|a, w| {
        if a.promo.close() {
            a.save_promo_state();
            w.main.global::<AppState>().set_promo_visible(false);
        }
    }));
    st.on_dialog_answer(with_app!(|a, w, choice: i32, text: SharedString| {
        dialog_answer(a, w, choice, text);
    }));

    fn set_count(a: &App, w: &Windows) {
        let n = a.filtered().len();
        w.main.global::<AppState>().set_worlds_count(strings::worlds_count(n, a.lang).into());
    }
    set_count(&app.borrow(), &w);

    // ── window close behaviour ──
    {
        let app = app.clone();
        let win = w.clone();
        w.main.window().on_close_requested(move || {
            let Ok(mut a) = app.try_borrow_mut() else { return CloseRequestResponse::HideWindow };
            if a.settings.close_to_tray && a.tray.is_some() {
                a.main_visible = false;
                if a.fullscreen {
                    set_fullscreen(&mut a, &win, false);
                }
            } else {
                let _ = slint::quit_event_loop();
            }
            CloseRequestResponse::HideWindow
        });
    }
    {
        let app = app.clone();
        let win = w.clone();
        w.mini.window().on_close_requested(move || {
            // closing the compact player never stops the sound
            if let Ok(mut a) = app.try_borrow_mut() {
                a.mini_visible = false;
                if a.tray.is_none() {
                    show_main(&mut a, &win);
                }
            }
            CloseRequestResponse::HideWindow
        });
    }

    // ── ~30 Hz tick: engine upkeep, schedule, morph, tray, scene; UI sync 20 Hz ──
    let timer = Timer::default();
    {
        let app = app.clone();
        let w = w.clone();
        let mut last = Instant::now();
        let mut sync_acc = 0.0f32;
        timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
            let Ok(mut guard) = app.try_borrow_mut() else { return };
            let a: &mut App = &mut guard;
            let dt = last.elapsed().as_secs_f32().min(0.5);
            last = Instant::now();
            a.maintain_engine();
            let st = w.main.global::<AppState>();
            a.poll_updates();
            if a.poll_user_load() {
                a.refresh_static(&st);
                set_count(a, &w);
            }
            if a.poll_covers() {
                a.refresh_worlds();
            }
            a.tick_schedule();
            // the banner is paced by total playback; it shows only in the visible main window
            if a.transport == Transport::Playing && !a.silent {
                a.settings.listened_sec += f64::from(dt);
            }
            if !a.silent && a.main_visible && !a.fullscreen && a.dialog.is_none() && !st.get_onboarding() {
                if !a.promo.visible
                    && app::promo_due(a.settings.listened_sec, a.settings.promo_due_sec, a.promo.shown)
                {
                    a.promo.show();
                    a.settings.promo_due_sec = a.settings.listened_sec + app::PROMO_GAP_LISTEN_SEC;
                    a.save_promo_state();
                }
                a.promo.step(dt);
            }
            if a.promo.visible != st.get_promo_visible() {
                st.set_promo_visible(a.promo.visible);
            }
            if a.promo.visible {
                if a.promo.lock_left() != st.get_promo_lock() {
                    st.set_promo_lock(a.promo.lock_left());
                }
                let slide = i32::try_from(a.promo.slide).unwrap_or(0);
                if slide != st.get_promo_slide() {
                    st.set_promo_slide(slide);
                }
            }
            let tick = a.director.tick(dt);
            a.send(tick.commands);
            if let Some(p) = tick.generated {
                tracing::info!(id = %p.id, name = %p.name_en, "auto-evolve world");
                let id = p.id.clone();
                a.push_generated(p);
                a.current = Some(id.clone());
                a.set_draft_base(&id);
                a.refresh_tray_worlds();
                a.start_cover_jobs();
            }
            // minimize → tray
            if a.main_visible && a.tray.is_some() && w.main.window().is_minimized() {
                hide_main(a, &w);
                w.main.window().set_minimized(false);
            }
            #[cfg(target_os = "macos")]
            if reopen::take() {
                show_main(a, &w);
            }
            let actions = a.tray.as_ref().map(|t| t.poll()).unwrap_or_default();
            for act in actions {
                match act {
                    tray::Action::ToggleWindow => {
                        if a.main_visible {
                            hide_main(a, &w);
                        } else {
                            if a.mini_visible {
                                let _ = w.mini.hide();
                                a.mini_visible = false;
                            }
                            show_main(a, &w);
                        }
                    }
                    tray::Action::Show => show_main(a, &w),
                    tray::Action::Hide => hide_main(a, &w),
                    tray::Action::Play => a.play(),
                    tray::Action::Pause => a.pause(),
                    tray::Action::Stop => a.stop(),
                    tray::Action::Preset(i) => {
                        if let Some(id) = a.tray_world(i) {
                            if a.draft_dirty() {
                                show_main(a, &w);
                            }
                            request(a, &w, Pending::Apply { id, play: true });
                        }
                    }
                    tray::Action::Mode(i) => a.set_mode_index(i),
                    tray::Action::Config => {
                        show_main(a, &w);
                        navigate(a, &w, 2);
                    }
                    tray::Action::Settings => {
                        show_main(a, &w);
                        navigate(a, &w, 3);
                    }
                    tray::Action::Products => open_products(a.lang),
                    tray::Action::SleepTimer(m) => a.set_sleep_timer(m),
                    tray::Action::Quit => {
                        let _ = slint::quit_event_loop();
                    }
                }
            }
            if a.fullscreen && a.pointer_at.elapsed() >= Duration::from_secs(3) && st.get_controls_visible() {
                st.set_controls_visible(false);
            }
            // no maximize (user request). The winit window is created lazily and Slint
            // re-enables the button on (re)creation, so enforce it every tick (cheap).
            if a.main_visible && !a.fullscreen {
                w.main.window().with_winit_window(|ww| {
                    let b = ww.enabled_buttons();
                    if b.contains(WindowButtons::MAXIMIZE) {
                        ww.set_enabled_buttons(b - WindowButtons::MAXIMIZE);
                    }
                    if ww.is_maximized() {
                        ww.set_maximized(false);
                    }
                });
            }
            let page = st.get_page();
            let visible = a.main_visible
                && !w.main.window().is_minimized()
                && (page == 0 || (page == 2 && st.get_studio_tab() == 2));
            a.render_scene(&st, dt, visible);
            sync_acc += dt;
            if sync_acc >= 0.05 {
                sync_acc = 0.0;
                if a.main_visible {
                    a.sync(&st);
                } else if let Some(t) = &a.tray {
                    t.set_state(a.transport.index(), a.mode_index(), a.main_visible);
                }
                if a.mini_visible {
                    a.sync_mini(&w.mini.global::<AppState>());
                }
            }
        });
    }

    // `--bench <state>`: silent, fixed state for CPU/RAM measurements (dev only)
    let bench = args.iter().position(|a| a == "--bench").and_then(|i| args.get(i + 1)).cloned();
    if let Some(dir) = shot_dir {
        shots::run(app.clone(), w.clone(), dir);
    } else if let Some(state) = bench {
        let mut a = app.borrow_mut();
        a.silent = true;
        a.send_master();
        show_main(&mut a, &w);
        // same window size as another build for a fair comparison, e.g. 1100x680
        if let Some((bw, bh)) = std::env::var("IRIDIUM_BENCH_SIZE").ok().and_then(|v| {
            let (x, y) = v.split_once('x')?;
            Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?))
        }) {
            w.main.window().set_size(slint::LogicalSize::new(bw, bh));
        }
        let st = w.main.global::<AppState>();
        match state.as_str() {
            "worlds" => st.set_page(1),
            "studio" => st.set_page(2),
            "paused" => a.pause(),
            "stopped" => a.stop(),
            "eco" => a.settings.viz_fps = 8,
            "hidden" => hide_main(&mut a, &w),
            _ => {}
        }
        tracing::info!(%state, "bench state");
    } else {
        let mut a = app.borrow_mut();
        if !(autostarted && a.tray.is_some()) {
            show_main(&mut a, &w);
        }
    }
    #[cfg(target_os = "macos")]
    reopen::install();
    slint::run_event_loop_until_quit()?;

    // persist settings + last session (not in screenshot mode)
    if std::env::args().any(|a| a == "--shot" || a == "--bench") {
        return Ok(());
    }
    let mut a = app.borrow_mut();
    a.settings.last_preset_id = a.current.clone();
    if let Err(e) = a.store.save_settings(&a.settings) {
        tracing::warn!(%e, "settings not saved");
    }
    let snap = a.director.snapshot("last_session", "Last session", "Прошлая сессия");
    if let Err(e) = a.store.save_presets(LAST_SESSION, &[snap]) {
        tracing::warn!(%e, "session not saved");
    }
    a.send(vec![Command::SetLevel { bus: Bus::Master, value: 0.0 }]);
    drop(a);
    std::thread::sleep(Duration::from_millis(120));
    Ok(())
}
