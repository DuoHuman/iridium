"""Regenerate lang/ru/LC_MESSAGES/dh-vibe.po from the @tr() strings in ui/*.slint.

Run from dh-vibe/: `python tools/gen_po.py`. Fails if a string has no Russian text
(the Rust test `slint_tr_strings_are_translated` checks the same). spec://vibe#gui-redesign
"""
import glob
import re
import sys

RU = {
    "Immersion": "Погружение", "Worlds": "Миры", "Studio": "Студия", "Settings": "Настройки",
    "Keep on top": "Поверх окон", "Open the main window": "Открыть главное окно",
    "Pause (Space)": "Пауза (Space)", "Play (Space)": "Играть (Space)", "Unmute": "Включить звук",
    "Mute": "Выключить звук", "Volume": "Громкость",
    "Stop: silence and reset the session time": "Стоп: тишина и сброс времени сессии",
    "Sound mode": "Режим звучания", "Variability": "Вариативность", "Full screen (F11)": "Полный экран (F11)",
    "Compact player": "Компактный плеер",
    "WELCOME": "ДОБРО ПОЖАЛОВАТЬ",
    "Living worlds of sound": "Живые звуковые миры",
    "iridium builds endless, never-repeating soundscapes from a live synthesizer and real nature recordings — a calm background for focus, work, rest and sleep.": "iridium собирает бесконечные, неповторяющиеся звуковые пространства из живого синтезатора и настоящих записей природы — спокойный фон для фокуса, работы, отдыха и сна.",
    "No loops": "Без петель",
    "Every hour sounds different": "Каждый час звучит по-новому",
    "Works quietly in the tray": "Тихо работает из трея",
    "WORLDS": "МИРЫ",
    "Pick a place to be": "Выберите, где побыть",
    "23 nature worlds: rain in the forest, sea shore, steppe at noon, a night pond. Click a card to listen, ▶ starts it at once.": "23 мира природы: дождь в лесу, морской берег, полдень в степи, ночной пруд. Нажмите на карточку, чтобы послушать, ▶ запускает сразу.",
    "Favourites and recents": "Избранное и недавние",
    "Search and collections": "Поиск и коллекции",
    "Your own worlds": "Свои миры",
    "AMBIENT": "АМБИЕНТ",
    "A synth layer you choose": "Синтезатор, который выбираете вы",
    "12 ambient presets live below the worlds. Play one on its own, or lay it over any world — iridium asks when you start a world.": "12 пресетов амбиента — под мирами. Слушайте их отдельно или поверх любого мира: iridium спросит при включении мира.",
    "Ambient only": "Только амбиент",
    "World + ambient": "Мир + амбиент",
    "World only": "Только мир",
    "IMMERSION": "ПОГРУЖЕНИЕ",
    "A scene that breathes": "Сцена, которая дышит",
    "Artwork of the world with rain, snow, embers and sparks in its own colours. F11 opens full screen; the picture button turns the animation off.": "Иллюстрация мира с дождём, снегом, искрами костра и огоньками в его собственных цветах. F11 — полный экран, кнопка с картинкой выключает анимацию.",
    "Full screen": "Полный экран",
    "Still-image mode": "Режим картинки",
    "Time of day from the clock": "Время суток по часам",
    "STUDIO": "СТУДИЯ",
    "Tune everything": "Настройте всё",
    "Moods on a radar, every sound source with its distance, events and expert synth parameters. Save the result as your own world.": "Настроения на радаре, каждый источник звука и его дальность, события и экспертные параметры синтеза. Сохраните результат как свой мир.",
    "Mood radar": "Радар настроений",
    "Source mixer": "Микшер источников",
    "Space and events": "Пространство и события",
    "ALWAYS AT HAND": "ВСЕГДА РЯДОМ",
    "Quiet, and there when needed": "Не мешает и всегда под рукой",
    "Closing the window keeps the sound in the tray. A compact player stays on top; start and stop on a schedule with a fade, or set a sleep timer.": "При закрытии окна звук остаётся в трее. Компактный плеер — поверх окон; старт и стоп по расписанию с затуханием или таймер сна.",
    "Schedule and sleep timer": "Расписание и таймер сна",
    "Skip": "Пропустить",
    "Close the tour (Esc)": "Закрыть знакомство (Esc)",
    "Back": "Назад",
    "Next": "Далее",
    "Start listening": "Начать слушать",
    "Show the tour": "Показать знакомство",
    "Walk through what iridium can do": "Пройтись по возможностям iridium",
    "Ask about the ambient when picking a world": "Спрашивать про амбиент при выборе мира",
    "Off: the last answer is used (world + ambient or world only)": "Если выключено — используется последний ответ (мир + амбиент или только мир)",
    "Made by": "Разработчик",
    "DuoHuman AI products": "Продукты DuoHuman AI",
    "Watch video": "Смотреть видео",
    "Open website": "Открыть сайт",
    "Previous": "Назад",
    "You can close it in a few seconds": "Закрыть можно через несколько секунд",
    "You can close this in {} s": "Закрыть можно через {} с",
    "It appears rarely: a few times per session at most": "Появляется редко: не более нескольких раз за сеанс",
    "Close": "Закрыть",
    "Open the DuoHuman website in the browser": "Открыть сайт DuoHuman в браузере",
    "WHAT IT IS": "ЧТО ЭТО",
    "HOW TO USE": "КАК ПОЛЬЗОВАТЬСЯ",
    "FEATURES": "ВОЗМОЖНОСТИ",
    "iridium is a generative ambient player: it builds endless, never-repeating soundscapes from a live synthesizer and real nature recordings. It is made for focus, work, reading, rest and sleep — a calm background that does not loop and does not demand attention.": "iridium — генеративный эмбиент-плеер: он собирает бесконечные, неповторяющиеся звуковые пространства из живого синтезатора и настоящих записей природы. Он нужен для концентрации, работы, чтения, отдыха и сна — спокойный фон, который не зацикливается и не требует внимания.",
    "A world combines nature sounds (rain, forest, birds, sea, fire, city…) placed near and far in space with an ambient synth layer whose mood follows the time of day.": "Мир сочетает звуки природы (дождь, лес, птицы, море, огонь, город…), расставленные вблизи и вдали, с синтезаторным эмбиентом, настроение которого следует за временем суток.",
    "1. Open Worlds and click a world card to listen; ▶ on a card starts it right away.": "1. Откройте «Миры» и нажмите на карточку мира, чтобы послушать; ▶ на карточке сразу запускает его.",
    "2. Below the worlds, pick an ambient: it plays on its own («Ambient only»); click a world again to bring the nature sounds back over it.": "2. Ниже миров выберите амбиент: он звучит сам по себе («Только эмбиент»); нажмите на мир, чтобы вернуть поверх него звуки природы.",
    "3. Immersion shows the living scene of the world; F11 opens full screen, the picture button switches the animation off.": "3. «Погружение» показывает живую сцену мира; F11 — полный экран, кнопка с картинкой выключает анимацию.",
    "4. Studio tunes everything: moods, sound sources and their distance, events, time of day; save the result as your own world.": "4. В «Студии» настраивается всё: настроения, источники звука и их дальность, события, время суток; результат сохраняется как ваш мир.",
    "5. The dock keeps play/pause, sound mode, variability and volume at hand; closing the window keeps the sound in the system tray.": "5. Нижняя панель держит под рукой воспроизведение, режим звучания, вариативность и громкость; при закрытии окна звук продолжает играть из трея.",
    "• Generative synthesis and real recordings mixed live: no loops, every hour sounds different.": "• Генеративный синтез и настоящие записи смешиваются вживую: никаких петель, каждый час звучит по-новому.",
    "• 23 nature worlds and 12 ambient presets that combine freely; favourites, recents, search and collections.": "• 23 мира природы и 12 пресетов амбиента, которые свободно сочетаются; избранное, недавние, поиск и коллекции.",
    "• Time of day follows the system clock and the sun at your location.": "• Время суток следует за системными часами и солнцем в вашей местности.",
    "• Studio with a mood radar, per-source mixer, spatial distances, events and expert parameters.": "• Студия с радаром настроений, микшером источников, пространственными дистанциями, событиями и экспертными параметрами.",
    "• Living scenes with weather particles, a still-image mode, full screen and a compact always-on-top player.": "• Живые сцены с частицами погоды, режим неподвижной картинки, полный экран и компактный плеер поверх окон.",
    "• Daily start and stop with a fade, sleep timer, autostart with Windows, your own sound folders.": "• Ежедневный старт и стоп с затуханием, таймер сна, автозапуск с Windows, собственные папки звуков.",
    "• Encrypted resource packs with verified downloadable updates.": "• Зашифрованные пакеты ресурсов с проверяемыми обновлениями по сети.",
    "Ambient": "Амбиент",
    "Selected": "Выбран",
    "The synth layer, chosen separately: it plays over any world and keeps its nature sounds": "Синтезаторный слой выбирается отдельно: он звучит поверх любого мира, а звуки природы остаются",
    "Sound mode and variability": "Режим звучания и вариативность",
    "Animation on — click to show a still image of the world": "Анимация включена — нажмите, чтобы показать неподвижное изображение мира",
    "Still image — click to turn the animation on": "Неподвижное изображение — нажмите, чтобы включить анимацию",
    "Audio device unavailable — retrying every 3 s. Check Settings → Playback.":
        "Аудиоустройство недоступно — повторяем каждые 3 с. Проверьте «Настройки → Воспроизведение».",
    "Tune this world": "Настроить мир",
    "Open the Studio with a draft of this world": "Открыть студию с черновиком этого мира",
    "Session time {}": "Время сессии {}", "Exit full screen (Esc)": "Выйти из полного экрана (Esc)",
    "Esc — exit": "Esc — выйти",
    "Playback, graphics and app behaviour": "Воспроизведение, графика и поведение приложения",
    "Playback": "Воспроизведение", "Audio device and how worlds change": "Аудиоустройство и смена миров",
    "Output device": "Устройство вывода", "World transition": "Смена мира",
    "Morph time when switching worlds": "Время плавного перехода между мирами", " s": " с",
    "Auto-change every": "Автосмена каждые", " min": " мин", "Visuals": "Визуализация",
    "Look and load of the living scene": "Вид и нагрузка живой сцены", "Scene": "Сцена",
    "Living scene: world artwork with weather particles; worlds without artwork use the abstract visualizer.":
        "Живая сцена: иллюстрация мира с частицами погоды; миры без иллюстрации показывают абстрактную визуализацию.",
    "Frame rate": "Частота кадров", "30 fps": "30 к/с", "15 fps": "15 к/с", "Eco 8 fps": "Эко 8 к/с",
    "Reduced motion": "Сниженная анимация",
    "No camera drift, particles or thunder glow": "Без движения камеры, частиц и отсветов грозы",
    "Window and language": "Окно и язык", "Compact player and system tray": "Компактный плеер и системный трей",
    "Language": "Язык", "Close to tray": "Закрывать в трей",
    "Closing the window keeps the sound playing; quit from the tray menu":
        "Закрытие окна не останавливает звук; выход — из меню трея",
    "Compact player on top": "Компактный плеер поверх окон", "Restore session": "Восстанавливать сессию",
    "Start with the last world and its edits": "Запускаться с последним миром и его правками",
    "Time of day": "Время суток", "Follow sunrise and sunset at your location": "По восходу и закату в вашем месте",
    "Time of day from the clock": "Время суток по часам", "Latitude": "Широта", "Longitude": "Долгота",
    "Shift, min": "Сдвиг, мин", "Schedule and sleep": "Расписание и сон",
    "Daily start / stop with a fade, sleep timer": "Ежедневный старт / стоп с затуханием, таймер сна",
    "Start at": "Старт в", "Stop at": "Стоп в", "After stop": "После остановки", "Sleep timer": "Таймер сна",
    "Start-up and keys": "Запуск и клавиши",
    "Windows autostart and keyboard shortcuts": "Автозапуск с Windows и горячие клавиши",
    "Start with Windows": "Запускать с Windows", "Starts hidden in the tray": "Запускается свёрнутым в трей",
    "Play right after autostart": "Сразу играть после автозапуска", "My sounds": "Мои звуки",
    "Folders with your own sounds: every sub-folder becomes a sound source; known packs (AuExtra) merge into iridium sounds":
        "Папки с вашими звуками: каждая подпапка — источник звука; известные пакеты (AuExtra) вливаются в звуки iridium",
    "Rescan": "Пересканировать", "Open folder": "Открыть папку",
    "Back to auto: the value follows the mood mix again": "Вернуть авто: значение снова следует смеси настроений",
    "Atmosphere character": "Характер атмосферы",
    "Independent mood weights — not normalised to 100": "Независимые веса настроений — не нормируются к 100",
    "Radar": "Радар", "Exact values": "Точная настройка",
    "Switch between the radar and six exact sliders": "Переключить радар и шесть точных слайдеров",
    "Follows the clock now; picking one by hand switches the clock off":
        "Сейчас по часам; ручной выбор отключит режим «по часам»",
    "Light and which sound events can happen": "Освещение и какие звуковые события возможны",
    "Sound layers": "Слои звучания",
    "Balance of the generated ambient and natural sounds": "Баланс генеративного эмбиента и природных звуков",
    "Nature sounds": "Звуки природы",
    "app-wide level, not saved with the world": "общий уровень, не сохраняется в мире", "Ambient": "Эмбиент",
    "How much the world changes by itself: activity drift, swells, pitch and key changes":
        "Насколько мир меняется сам: дрейф активности, нарастания, высота и смена тональности",
    "Nature sound mixer": "Микшер природных звуков",
    "Values are source weights (how often and how present), not exact loudness":
        "Значения — веса источников (как часто и насколько заметно), а не точная громкость",
    "Filter sources": "Фильтр источников", "No sources match the filter": "Нет источников под фильтр",
    "Scene context": "Контекст сцены", "Current world configuration": "Текущая конфигурация мира",
    "DISTANCE": "ДИСТАНЦИЯ", "Near": "Близко",
    "How close events can sound (same value as in the Space tab)":
        "Насколько близко могут звучать события (то же значение, что во вкладке «Пространство»)",
    "Far": "Далеко",
    "How far events can sound (same value as in the Space tab)":
        "Насколько далеко могут звучать события (то же значение, что во вкладке «Пространство»)",
    "Level": "Уровень", "not saved with the world": "не сохраняется в мире", "Sound character": "Характер звучания",
    "Parameters of the generative synthesis; ↺ returns a value to the mood mix":
        "Параметры генеративного синтеза; ↺ возвращает значение к смеси настроений",
    "SYNTH VOICES": "ГОЛОСА СИНТЕЗА", "Sound field": "Звуковое поле",
    "Illustration driven by the live sound — not an FFT analyser": "Иллюстрация по живому звуку — не анализатор FFT",
    "Ambient level": "Уровень эмбиента",
    "Tape and feedback parameters are in the Expert tab.": "Параметры ленты и обратной связи — во вкладке «Эксперт».",
    "Acoustic scene": "Акустическая сцена", "Distances and spatial effects": "Дистанции и пространственные эффекты",
    "Distance: near": "Дистанция: близко",
    "Closest position of events: louder, brighter": "Ближайшее положение событий: громче и ярче",
    "Distance: far": "Дистанция: далеко",
    "Farthest position of events: quieter, darker": "Дальнее положение событий: тише и глуше",
    "Near and far are independent, not one crossfader. Each event picks a random distance between them.":
        "«Близко» и «далеко» независимы, это не один кроссфейдер. Каждое событие выбирает случайную дистанцию между ними.",
    "Spatial model": "Пространственная модель",
    "A schematic of near and far sources — not real coordinates":
        "Условная схема ближних и дальних источников — не реальные координаты",
    "World dynamics": "Динамика мира", "Variability, auto-change and generation": "Вариативность, автосмена и генерация",
    "Auto-change (Journey)": "Автосмена («Путешествие»)",
    "Every few minutes a new random world morphs in. Picking a world by hand turns it off.":
        "Раз в несколько минут плавно приходит новый случайный мир. Ручной выбор мира её выключает.",
    "Every": "Каждые", "Transition": "Переход",
    "Morph time when switching worlds (also used by auto-change)": "Время плавного перехода между мирами (и для автосмены)",
    "New random world": "Новый случайный мир",
    "The generator builds a new world for the current mode and time of day and morphs into it":
        "Генератор строит новый мир для текущего режима и времени суток и плавно переходит в него",
    "The new world appears in Worlds → Generated (this session only). Saved worlds are never changed; save it from the Studio to keep it.":
        "Новый мир появится в «Мирах» → «Сгенерированные» (только в этой сессии). Сохранённые миры не меняются; чтобы оставить мир, сохраните его в студии.",
    "Recent events": "Последние события",
    "Real data from the engine (polled 20 times a second)": "Реальные данные движка (опрос 20 раз в секунду)",
    "No events yet": "Событий пока нет",
    "Events (a wolf, thunder, a bird…) appear while the world plays and has event sources above zero.":
        "События (волк, гром, птица…) появляются, пока мир играет и у источников событий вес больше нуля.",
    "Events this session": "Событий за сессию", "Last event": "Последнее событие",
    "Low-level parameters": "Низкоуровневые параметры",
    "Original ranges and algorithms; values are normalised 0–100": "Исходные диапазоны и алгоритмы; значения нормированы 0–100",
    "MOTION": "ДВИЖЕНИЕ", "Animation depth": "Глубина «дыхания»",
    "How far parameters breathe around their values": "Насколько параметры «дышат» вокруг своих значений",
    "Animation rate": "Скорость «дыхания»", "How fast parameters breathe": "Как быстро параметры «дышат»",
    "Diagnostics": "Диагностика", "Live data of the audio engine": "Данные аудиодвижка в реальном времени",
    "World studio": "Создание мира", "Draft — changed": "Черновик — изменён", "No changes": "Без изменений",
    "Live preview": "Предпрослушивание в реальном времени", "Reset": "Сбросить",
    "Discard all draft changes and return to the saved world": "Отбросить все правки черновика и вернуться к сохранённому миру",
    "Save": "Сохранить", "Save as a new world or overwrite your own world": "Сохранить как новый мир или перезаписать свой",
    "Atmosphere": "Атмосфера", "Nature": "Природа", "Space": "Пространство", "Events": "События", "Expert": "Эксперт",
    "Playing": "Играет", "Remove from favourites": "Убрать из избранного", "Add to favourites": "В избранное",
    "More actions": "Ещё действия", "Pause": "Пауза", "Play": "Играть", "Tune in Studio": "Настроить в студии",
    "Duplicate": "Дублировать", "Rename": "Переименовать", "Delete": "Удалить", "LIBRARY": "БИБЛИОТЕКА",
    "COLLECTIONS": "КОЛЛЕКЦИИ", "Sound worlds": "Звуковые миры",
    "Pick an environment or create your own": "Выберите среду или создайте собственную", "Create world": "Создать мир",
    "New draft in the Studio from the current world; saved worlds are not changed":
        "Новый черновик в студии из текущего мира; сохранённые миры не меняются",
    "All": "Все", "Search worlds, sounds…": "Поиск миров, звуков…", "Nothing found": "Ничего не найдено",
    "No favourites yet": "В избранном пока пусто", "No worlds of your own yet": "Своих миров пока нет",
    "Nothing played yet": "Пока ничего не играло", "No generated worlds in this session": "В этой сессии миров ещё не генерировали",
    "Try another word or clear the filters": "Попробуйте другое слово или сбросьте фильтры",
    "Mark worlds with the heart to keep them here": "Отмечайте миры сердечком, чтобы они были здесь",
    "Tune a world in the Studio and save a copy": "Настройте мир в студии и сохраните копию",
    "Studio → Events → New random world": "Студия → События → Новый случайный мир",
    "Resources": "Ресурсы",
    "Encrypted sound packs shipped with iridium and their updates":
        "Зашифрованные пакеты звуков iridium и их обновления",
    "Update source": "Источник обновлений",
    "https://… address of the resource manifest (JSON)": "https://… адрес манифеста ресурсов (JSON)",
    "Nothing about you is sent: only the manifest and the packs are downloaded. Packs are verified (checksum and header) before they are used.":
        "О вас ничего не передаётся: скачиваются только манифест и пакеты. Перед использованием пакеты проверяются (контрольная сумма и заголовок).",
    "Check for updates": "Проверить обновления", "Download / update": "Скачать / обновить",
    "Check for updates on start": "Проверять обновления при запуске",
    "Only checks; downloading always needs your click": "Только проверка; загрузка — всегда по вашему нажатию",
    "Cache decoded sounds": "Кэшировать декодированные звуки",
    "Faster start with large sound folders; uses disk space in the data folder, bound to this computer":
        "Быстрее запуск с большими папками звуков; занимает место в папке данных, привязан к этому компьютеру",
    "About": "О приложении", "Version, components and licences": "Версия, компоненты и лицензии",
    "CREDITS AND LICENCES": "АВТОРЫ И ЛИЦЕНЗИИ",
    "Inter typeface — SIL Open Font License 1.1 (ui/fonts/Inter-OFL.txt).":
        "Шрифт Inter — SIL Open Font License 1.1 (ui/fonts/Inter-OFL.txt).",
    "User interface built with Slint under the Slint Royalty-free License 2.0.":
        "Интерфейс построен на Slint по лицензии Slint Royalty-free License 2.0.",
    "Nature sound primitives generated with ElevenLabs Sound Effects.":
        "Природные звуки-примитивы сгенерированы с помощью ElevenLabs Sound Effects.",
    "AuExtra nature recordings come from Aura (umopit.ru).": "Природные записи AuExtra взяты из Aura (umopit.ru).",
    "World cover images are generated concept art.": "Обложки миров — сгенерированный концепт-арт.",
    "Open data folder": "Открыть папку данных",
}


def esc(s):
    return s.replace("\\", "\\\\").replace('"', '\\"')


def main():
    ids = []
    for f in sorted(glob.glob("ui/*.slint")):
        for m in re.finditer(r'@tr\("((?:[^"\\]|\\.)*)"', open(f, encoding="utf-8").read()):
            if m.group(1) not in ids:
                ids.append(m.group(1))
    missing = [i for i in ids if i not in RU]
    if missing:
        print("MISSING", missing)
        sys.exit(1)
    nl = "\\n"
    out = [
        'msgid ""', 'msgstr ""',
        f'"Content-Type: text/plain; charset=UTF-8{nl}"',
        f'"Language: ru{nl}"',
        f'"Plural-Forms: nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);{nl}"',
        "",
    ]
    for i in ids:
        out += [f'msgid "{i}"', f'msgstr "{esc(RU[i])}"', ""]
    with open("lang/ru/LC_MESSAGES/dh-vibe.po", "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out))
    print(len(ids), "strings")


if __name__ == "__main__":
    main()
