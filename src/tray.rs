//! System tray icon + menu (tray-icon / muda). Polled from the UI timer.
use crate::strings::Strings;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ToggleWindow,
    Show,
    Hide,
    Play,
    Pause,
    Stop,
    Preset(usize),
    /// index into the mode selector (0 = auto)
    Mode(usize),
    /// quick sleep timer, minutes (0 = off)
    SleepTimer(u32),
    Config,
    Settings,
    /// open the DuoHuman AI products page
    Products,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    show: MenuItem,
    hide: MenuItem,
    play: MenuItem,
    pause: MenuItem,
    stop: MenuItem,
    presets_menu: Submenu,
    preset_items: Vec<CheckMenuItem>,
    mode_menu: Submenu,
    mode_items: Vec<CheckMenuItem>,
    sleep_menu: Submenu,
    sleep_items: Vec<CheckMenuItem>,
    config: MenuItem,
    settings: MenuItem,
    products: MenuItem,
    quit: MenuItem,
}

pub const SLEEP_MINUTES: [u32; 6] = [0, 15, 30, 45, 60, 90];

fn sleep_label(s: &Strings, m: u32) -> String {
    if m == 0 {
        s.sleep_off.to_string()
    } else {
        format!("{m} {}", s.minutes)
    }
}

/// Procedural 32×32 icon: an iridescent orb.
fn icon_rgba() -> Vec<u8> {
    const N: usize = 32;
    let mut px = Vec::with_capacity(N * N * 4);
    for y in 0..N {
        for x in 0..N {
            let dx = (x as f32 + 0.5) / N as f32 - 0.5;
            let dy = (y as f32 + 0.5) / N as f32 - 0.5;
            let d = (dx * dx + dy * dy).sqrt() * 2.0;
            let a = ((1.0 - d) * 3.0).clamp(0.0, 1.0);
            let ang = dy.atan2(dx);
            let glow = (1.0 - d).max(0.0).powf(0.5);
            let r = (128.0 + 110.0 * ang.cos()) * glow + 20.0;
            let g = (128.0 + 110.0 * (ang + 2.1).cos()) * glow + 20.0;
            let b = (150.0 + 100.0 * (ang + 4.2).cos()) * glow + 30.0;
            px.extend_from_slice(&[r.min(255.0) as u8, g.min(255.0) as u8, b.min(255.0) as u8, (a * 255.0) as u8]);
        }
    }
    px
}

impl Tray {
    pub fn new(s: &Strings, mode_names: &[String]) -> Result<Self, String> {
        let e = |e: tray_icon::menu::Error| e.to_string();
        let show = MenuItem::new(s.tray_show, true, None);
        let hide = MenuItem::new(s.tray_hide, true, None);
        let play = MenuItem::new(s.play, true, None);
        let pause = MenuItem::new(s.pause, true, None);
        let stop = MenuItem::new(s.stop, true, None);
        let presets_menu = Submenu::new(s.tray_presets, true);
        let mode_menu = Submenu::new(s.mode, true);
        let mode_items: Vec<CheckMenuItem> =
            mode_names.iter().enumerate().map(|(i, n)| CheckMenuItem::new(n, true, i == 0, None)).collect();
        for m in &mode_items {
            mode_menu.append(m).map_err(e)?;
        }
        let sleep_menu = Submenu::new(s.sleep_timer, true);
        let sleep_items: Vec<CheckMenuItem> =
            SLEEP_MINUTES.iter().map(|m| CheckMenuItem::new(sleep_label(s, *m), true, *m == 0, None)).collect();
        for m in &sleep_items {
            sleep_menu.append(m).map_err(e)?;
        }
        let config = MenuItem::new(s.configurator, true, None);
        let settings = MenuItem::new(s.settings, true, None);
        let products = MenuItem::new(s.tray_products, true, None);
        let quit = MenuItem::new(s.tray_quit, true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &show,
            &hide,
            &PredefinedMenuItem::separator(),
            &play,
            &pause,
            &stop,
            &PredefinedMenuItem::separator(),
            &presets_menu,
            &mode_menu,
            &sleep_menu,
            &PredefinedMenuItem::separator(),
            &config,
            &settings,
            &PredefinedMenuItem::separator(),
            &products,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(e)?;
        let icon = Icon::from_rgba(icon_rgba(), 32, 32).map_err(|e| e.to_string())?;
        let tray = TrayIconBuilder::new()
            .with_tooltip("iridium")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            _icon: tray,
            show,
            hide,
            play,
            pause,
            stop,
            presets_menu,
            preset_items: Vec::new(),
            mode_menu,
            mode_items,
            sleep_menu,
            sleep_items,
            config,
            settings,
            products,
            quit,
        })
    }

    pub fn set_labels(&self, s: &Strings, mode_names: &[String]) {
        self.show.set_text(s.tray_show);
        self.hide.set_text(s.tray_hide);
        self.play.set_text(s.play);
        self.pause.set_text(s.pause);
        self.stop.set_text(s.stop);
        self.presets_menu.set_text(s.tray_presets);
        self.mode_menu.set_text(s.mode);
        for (item, name) in self.mode_items.iter().zip(mode_names) {
            item.set_text(name);
        }
        self.sleep_menu.set_text(s.sleep_timer);
        for (item, m) in self.sleep_items.iter().zip(SLEEP_MINUTES) {
            item.set_text(sleep_label(s, m));
        }
        self.config.set_text(s.configurator);
        self.settings.set_text(s.settings);
        self.products.set_text(s.tray_products);
        self.quit.set_text(s.tray_quit);
    }

    /// Rebuild the presets submenu (current one checked).
    pub fn set_presets(&mut self, names: &[String], current: Option<usize>) {
        for item in self.preset_items.drain(..) {
            let _ = self.presets_menu.remove(&item);
        }
        for (i, n) in names.iter().enumerate() {
            let item = CheckMenuItem::new(n, true, current == Some(i), None);
            if self.presets_menu.append(&item).is_ok() {
                self.preset_items.push(item);
            }
        }
    }

    /// Tick the active sleep-timer entry (minutes, 0 = off).
    pub fn set_sleep(&self, minutes: u32) {
        for (item, m) in self.sleep_items.iter().zip(SLEEP_MINUTES) {
            item.set_checked(m == minutes);
        }
    }

    pub fn set_state(&self, transport: i32, mode_index: usize, visible: bool) {
        self.play.set_enabled(transport != 0);
        self.pause.set_enabled(transport == 0);
        self.stop.set_enabled(transport != 2);
        for (i, m) in self.mode_items.iter().enumerate() {
            m.set_checked(i == mode_index);
        }
        self.show.set_enabled(!visible);
        self.hide.set_enabled(visible);
    }

    /// Drain pending tray + menu events.
    pub fn poll(&self) -> Vec<Action> {
        let mut out = Vec::new();
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                out.push(Action::ToggleWindow);
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let id = ev.id();
            let simple = [
                (&self.show, Action::Show),
                (&self.hide, Action::Hide),
                (&self.play, Action::Play),
                (&self.pause, Action::Pause),
                (&self.stop, Action::Stop),
                (&self.config, Action::Config),
                (&self.settings, Action::Settings),
                (&self.products, Action::Products),
                (&self.quit, Action::Quit),
            ];
            if let Some((_, a)) = simple.iter().find(|(item, _)| item.id() == id) {
                out.push(*a);
            } else if let Some(i) = self.preset_items.iter().position(|p| p.id() == id) {
                out.push(Action::Preset(i));
            } else if let Some(i) = self.mode_items.iter().position(|m| m.id() == id) {
                out.push(Action::Mode(i));
            } else if let Some(i) = self.sleep_items.iter().position(|m| m.id() == id) {
                out.push(Action::SleepTimer(SLEEP_MINUTES[i]));
            }
        }
        out
    }
}
