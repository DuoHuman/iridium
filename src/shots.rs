//! `--shot <dir>`: real screenshots of the running app (every screen, several
//! window sizes) via `Window::take_snapshot`. Audio output is silenced; use
//! `IRIDIUM_DATA_DIR` so the user's settings are never touched.
//! spec://vibe#gui-redesign
//! `IRIDIUM_SHOT_SET=dpi` limits the run to a few screens (for scale-factor runs).

use crate::app::{App, Dialog};
use crate::{AppState, Windows};
use slint::{ComponentHandle, LogicalSize, Timer};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Copy)]
enum Target {
    Main,
    Mini,
}

type Setup = Rc<dyn Fn(&mut App, &Windows)>;

struct Step {
    name: String,
    size: (f32, f32),
    target: Target,
    setup: Setup,
    wait_ms: u64,
}

fn step(name: &str, size: (f32, f32), wait_ms: u64, setup: impl Fn(&mut App, &Windows) + 'static) -> Step {
    Step { name: name.into(), size, target: Target::Main, setup: Rc::new(setup), wait_ms }
}

fn page(p: i32, tab: i32) -> impl Fn(&mut App, &Windows) {
    move |a: &mut App, w: &Windows| {
        let st = w.main.global::<AppState>();
        if a.fullscreen {
            a.fullscreen = false;
            w.main.window().set_fullscreen(false);
            st.set_fullscreen(false);
        }
        a.dialog = None;
        st.set_dialog(0);
        st.set_page(p);
        st.set_studio_tab(tab);
        if a.transport != crate::state::Transport::Playing {
            a.play();
        }
    }
}

fn save_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(rgba).map_err(|e| e.to_string())
}

fn plan() -> Vec<Step> {
    let dpi_only = std::env::var("IRIDIUM_SHOT_SET").is_ok_and(|v| v == "dpi");
    let mut v = Vec::new();
    // `IRIDIUM_SHOT_SET=promo`: the DuoHuman products banner, one shot per slide
    if std::env::var("IRIDIUM_SHOT_SET").is_ok_and(|v| v == "promo") {
        for i in 0..crate::app::PRODUCTS.len() {
            v.push(step(&format!("promo_{i}"), (1258.0, 887.0), 1200, move |a, w| {
                page(0, 0)(a, w);
                if !a.promo.visible {
                    a.promo.show();
                }
                // past the close lock, on the wanted slide
                a.promo.age = crate::app::PROMO_LOCK_SEC + 1.0;
                a.promo.go(i);
                let st = w.main.global::<AppState>();
                st.set_promo_visible(true);
                st.set_promo_slide(i as i32);
                st.set_promo_lock(0);
            }));
        }
        return v;
    }
    let sizes: &[(f32, f32, &str)] = if dpi_only {
        &[(1258.0, 887.0, "1258x887")]
    } else {
        &[
            (1440.0, 900.0, "1440x900"),
            (1258.0, 887.0, "1258x887"),
            (1024.0, 640.0, "1024x640"),
            (750.0, 582.0, "750x582"),
            (1920.0, 1080.0, "1920x1080"),
        ]
    };
    for (wd, ht, tag) in sizes {
        let s = (*wd, *ht);
        let full = *tag == "1440x900";
        v.push(step(&format!("{tag}_01_immersion_play"), s, 2600, page(0, 0)));
        if full {
            v.push(step(&format!("{tag}_02_immersion_paused"), s, 2600, |a, w| {
                page(0, 0)(a, w);
                a.pause();
            }));
        }
        v.push(step(&format!("{tag}_03_worlds"), s, 1500, page(1, 0)));
        let tabs: &[(i32, &str)] = if full {
            &[
                (0, "04_studio_atmosphere"),
                (1, "05_studio_nature"),
                (2, "06_studio_ambient"),
                (3, "07_studio_space"),
                (4, "08_studio_events"),
                (5, "09_studio_expert"),
            ]
        } else if dpi_only {
            &[(0, "04_studio_atmosphere")]
        } else {
            &[(0, "04_studio_atmosphere"), (1, "05_studio_nature")]
        };
        for (t, n) in tabs {
            v.push(step(&format!("{tag}_{n}"), s, 1300, page(2, *t)));
        }
        if !dpi_only {
            v.push(step(&format!("{tag}_10_settings"), s, 1300, page(3, 0)));
            if full {
                v.push(step(&format!("{tag}_17_worlds_ambients"), s, 1200, |a, w| {
                    page(1, 0)(a, w);
                    // the grid is created on the next frame; scroll once it exists
                    let main = w.main.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(400), move || {
                        if let Some(m) = main.upgrade() {
                            let st = m.global::<AppState>();
                            st.set_worlds_scroll_end(st.get_worlds_scroll_end() + 1);
                        }
                    });
                }));
                v.push(step(&format!("{tag}_18_onboarding_1"), s, 1500, |a, w| {
                    page(0, 0)(a, w);
                    a.show_onboarding(&w.main.global::<AppState>());
                }));
                v.push(step(&format!("{tag}_19_onboarding_3"), s, 1500, |_a, w| {
                    w.main.global::<AppState>().set_onboarding_step(2);
                }));
                v.push(step(&format!("{tag}_20_onboarding_6"), s, 1500, |_a, w| {
                    w.main.global::<AppState>().set_onboarding_step(5);
                }));
                v.push(step(&format!("{tag}_16_settings_bottom"), s, 1000, |a, w| {
                    w.main.global::<AppState>().set_onboarding(false);
                    page(3, 0)(a, w);
                    let main = w.main.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(400), move || {
                        if let Some(m) = main.upgrade() {
                            let st = m.global::<AppState>();
                            st.set_settings_scroll_end(st.get_settings_scroll_end() + 1);
                        }
                    });
                }));
            }
        }
        if full {
            v.push(step(&format!("{tag}_13_save_dialog"), s, 1000, |a, w| {
                page(2, 0)(a, w);
                a.dialog = Some(Dialog::Save);
                a.show_dialog(&w.main.global::<AppState>());
            }));
            v.push(step(&format!("{tag}_14_worlds_search_empty"), s, 1000, |a, w| {
                page(1, 0)(a, w);
                a.filter.query = "zzz-нет".into();
                w.main.global::<AppState>().set_query("zzz-нет".into());
                a.refresh_worlds();
            }));
            v.push(step(&format!("{tag}_15_worlds_restore_filter"), s, 600, |a, w| {
                a.filter.query.clear();
                w.main.global::<AppState>().set_query("".into());
                a.refresh_worlds();
                page(0, 0)(a, w);
            }));
        }
    }
    if !dpi_only {
        v.push(step("11_fullscreen", (1440.0, 900.0), 2800, |a, w| {
            page(0, 0)(a, w);
            a.fullscreen = true;
            a.pointer_at = std::time::Instant::now();
            w.main.window().set_fullscreen(true);
            w.main.global::<AppState>().set_fullscreen(true);
        }));
        let mut mini = step("12_mini_player", (380.0, 200.0), 1500, |a, w| {
            page(0, 0)(a, w);
            if let Err(e) = w.mini.show() {
                tracing::warn!(%e, "mini");
            }
            a.mini_visible = true;
            a.sync_mini(&w.mini.global::<AppState>());
        });
        mini.target = Target::Mini;
        v.push(mini);
    }
    v
}

pub fn run(app: Rc<RefCell<App>>, w: Rc<Windows>, dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    {
        let mut a = app.borrow_mut();
        a.silent = true;
        a.send_master();
        a.main_visible = true;
    }
    if let Err(e) = w.main.show() {
        tracing::error!(%e, "show");
        return;
    }
    let steps = Rc::new(plan());
    let idx = Rc::new(RefCell::new(0usize));
    let timer = Rc::new(Timer::default());
    // first step after covers/user sounds had a moment to load
    schedule(app, w, dir, steps, idx, timer, 3500);
}

fn schedule(
    app: Rc<RefCell<App>>,
    w: Rc<Windows>,
    dir: PathBuf,
    steps: Rc<Vec<Step>>,
    idx: Rc<RefCell<usize>>,
    timer: Rc<Timer>,
    wait: u64,
) {
    let t2 = timer.clone();
    timer.start(slint::TimerMode::SingleShot, Duration::from_millis(wait), move || {
        let i = *idx.borrow();
        let Some(s) = steps.get(i) else {
            tracing::info!(dir = %dir.display(), "screenshots done");
            let _ = slint::quit_event_loop();
            return;
        };
        if let Ok(mut a) = app.try_borrow_mut() {
            w.main.window().set_size(LogicalSize::new(s.size.0, s.size.1));
            (s.setup)(&mut a, &w);
            let st = w.main.global::<AppState>();
            a.sync(&st);
        }
        // capture after the screen had time to settle
        let (app2, w2, dir2, steps2, idx2, t3) =
            (app.clone(), w.clone(), dir.clone(), steps.clone(), idx.clone(), t2.clone());
        let cap = Rc::new(Timer::default());
        let cap2 = cap.clone();
        cap.start(slint::TimerMode::SingleShot, Duration::from_millis(s.wait_ms), move || {
            let _keep = &cap2;
            let s = &steps2[*idx2.borrow()];
            let snap = match s.target {
                Target::Main => w2.main.window().take_snapshot(),
                Target::Mini => w2.mini.window().take_snapshot(),
            };
            match snap {
                Ok(buf) => {
                    let path = dir2.join(format!("{}.png", s.name));
                    match save_png(&path, buf.width(), buf.height(), buf.as_bytes()) {
                        Ok(()) => {
                            tracing::info!(file = %path.display(), w = buf.width(), h = buf.height(), "screenshot")
                        }
                        Err(e) => tracing::warn!(%e, "png"),
                    }
                }
                Err(e) => tracing::warn!(%e, "snapshot"),
            }
            *idx2.borrow_mut() += 1;
            schedule(app2.clone(), w2.clone(), dir2.clone(), steps2.clone(), idx2.clone(), t3.clone(), 50);
        });
        // `cap` lives on through the `cap2` clone captured by its own closure
    });
}
