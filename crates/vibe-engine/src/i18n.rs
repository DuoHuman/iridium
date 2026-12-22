//! Display names (en/ru) for engine-level entities: moods, params, categories,
//! time of day, modes. UI chrome strings live in the GUI crate. spec://vibe#i18n

use crate::library::TimeOfDay;
use crate::params::{Mode, Param};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Ru,
}

impl Lang {
    pub fn key(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ru => "ru",
        }
    }
    pub fn from_key(k: &str) -> Option<Lang> {
        match k {
            "en" => Some(Lang::En),
            "ru" => Some(Lang::Ru),
            _ => None,
        }
    }
    /// Best guess from a locale tag like "ru-RU" / "en_US.UTF-8".
    pub fn from_locale(tag: &str) -> Lang {
        if tag.to_ascii_lowercase().starts_with("ru") {
            Lang::Ru
        } else {
            Lang::En
        }
    }
}

fn pick(lang: Lang, en: &'static str, ru: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Ru => ru,
    }
}

pub fn mood(key: &str, lang: Lang) -> String {
    let (en, ru) = match key {
        "calm" => ("Calm", "Покой"),
        "dark" => ("Dark", "Мрак"),
        "frozen" => ("Frozen", "Стужа"),
        "warm" => ("Warm", "Тепло"),
        "ethereal" => ("Ethereal", "Эфир"),
        "night" => ("Night", "Ночь"),
        other => return other.to_string(),
    };
    pick(lang, en, ru).to_string()
}

pub fn param(p: Param, lang: Lang) -> &'static str {
    match p {
        Param::Brightness => pick(lang, "Brightness", "Яркость"),
        Param::Density => pick(lang, "Density", "Плотность"),
        Param::Warmth => pick(lang, "Warmth", "Теплота"),
        Param::Space => pick(lang, "Space", "Пространство"),
        Param::Decay => pick(lang, "Decay", "Затухание"),
        Param::TapeFeedback => pick(lang, "Tape feedback", "Петля ленты"),
        Param::TapeWow => pick(lang, "Wow & flutter", "Детонация"),
        Param::NoiseColor => pick(lang, "Noise color", "Цвет шума"),
        Param::Bloom => pick(lang, "Bloom", "Расцвет (FDN→лента)"),
        Param::Drone => pick(lang, "Drone", "Дрон"),
        Param::Pad => pick(lang, "Pad", "Пэд"),
        Param::Modal => pick(lang, "Bells", "Колокола"),
        Param::NoiseBed => pick(lang, "Noise bed", "Шумовой фон"),
    }
}

pub fn category(key: &str, lang: Lang) -> String {
    if let Some(user) = key.strip_prefix(crate::library::USER_PREFIX) {
        return format!("★ {}", user.replace('_', " "));
    }
    let (en, ru) = match key {
        "rain" => ("Rain", "Дождь"),
        "thunder" => ("Thunder", "Гром"),
        "wind" => ("Wind", "Ветер"),
        "blizzard" => ("Blizzard", "Вьюга"),
        "fire" => ("Campfire", "Костёр"),
        "fire_events" => ("Fire crackle", "Треск углей"),
        "water" => ("Stream", "Ручей"),
        "birds" => ("Birds", "Птицы"),
        "insects" => ("Insects", "Насекомые"),
        "frogs" => ("Frogs", "Лягушки"),
        "night_animals" => ("Night animals", "Ночные звери"),
        "forest" => ("Forest", "Лес"),
        "countryside" => ("Countryside", "Загород"),
        "city" => ("City", "Город"),
        "cafe" => ("Cafe", "Кафе"),
        "forest_birds" => ("Forest birds", "Лесные птицы"),
        "small_animals" => ("Small animals", "Мелкие звери"),
        "waterbirds" => ("Waterbirds", "Водоплавающие"),
        "raptors" => ("Birds of prey", "Хищные птицы"),
        "sea" => ("Sea", "Море"),
        "lake" => ("Lake", "Озеро"),
        "marsh" => ("Marsh", "Болото"),
        "nightingales" => ("Nightingales", "Соловьи"),
        other => return other.replace('_', " "),
    };
    pick(lang, en, ru).to_string()
}

pub fn time_of_day(t: TimeOfDay, lang: Lang) -> &'static str {
    match t {
        TimeOfDay::Any => pick(lang, "Any time", "Любое время"),
        TimeOfDay::Dawn => pick(lang, "Dawn", "Рассвет"),
        TimeOfDay::Day => pick(lang, "Day", "День"),
        TimeOfDay::Dusk => pick(lang, "Dusk", "Сумерки"),
        TimeOfDay::Night => pick(lang, "Night", "Ночь"),
    }
}

pub fn mode(m: Mode, lang: Lang) -> &'static str {
    match m {
        Mode::Full => pick(lang, "Ambient + sounds", "Эмбиент + звуки"),
        Mode::Samples => pick(lang, "Sounds only", "Только звуки"),
        Mode::Synth => pick(lang, "Ambient only", "Только эмбиент"),
    }
}

/// Joiner for generated preset names ("Rain & Wolves" / "Дождь и волки").
pub fn and(lang: Lang) -> &'static str {
    pick(lang, " & ", " и ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::builtin_moods;

    #[test]
    fn every_builtin_name_is_translated() {
        for m in builtin_moods() {
            assert_ne!(mood(m.key, Lang::Ru), m.key);
        }
        let manifest = crate::library::Manifest::load(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/primitives.toml"),
        )
        .unwrap();
        for p in &manifest.primitives {
            assert_ne!(category(&p.category, Lang::Ru), p.category.replace('_', " "), "{}", p.category);
        }
    }

    #[test]
    fn locale_detection() {
        assert_eq!(Lang::from_locale("ru-RU"), Lang::Ru);
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale(""), Lang::En);
    }
}
