<div align="center">

# iridium

**Living worlds of sound.** An endless, never-repeating soundscape player for Windows and macOS: rain in
a forest, a night pond, a steppe at noon. Built from a live synthesizer and real nature
recordings, with a calm artwork scene on top.

[![CI](https://github.com/DuoHuman/iridium/actions/workflows/ci.yml/badge.svg)](https://github.com/DuoHuman/iridium/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-b3cba9.svg)](LICENSE)
![Platform: Windows and macOS](https://img.shields.io/badge/platform-Windows%2010%2F11%20%7C%20macOS%20(Apple%20silicon)-24372e.svg)

[Download](https://github.com/progressionnetwork/iridium-releases/releases) ·
[Website](https://iridium.duohuman.ai) ·
[Русский](README.ru.md) ·
[Architecture](docs/ARCHITECTURE.md)

<img src="docs/screenshots/immersion.jpg" alt="iridium: the Rainy Night world in Immersion" width="860">

</div>

## What it is

iridium is the ideological, more modern continuation of [Aura](https://umopit.ru/Aura.htm), the
nature-sound mixer: the same idea of living worlds with an "activity" slider, links between
sounds and a schedule by time of day and sunrise, rebuilt with a live synthesizer, smooth
day-to-night transitions, a studio, a tray player and a modern interface. It is an independent
project, not affiliated with or endorsed by the authors of Aura.

iridium plays background sound for deep work, rest and sleep. There is nothing to compose and
no playlist: pick a **world** and it keeps going, and it does not loop. Every hour sounds
different.

- **23 sound worlds** with their own artwork: forest rain, sea shore, summer meadow, snowy
  taiga, blizzard, campfire, night city, deep space and more.
- **No loops.** A synthesizer (drones, pads, bells, noise through a feedback delay network and a
  tape loop) is mixed with stochastic nature events and cross-fading beds. Worlds morph into each
  other without clicks.
- **Ambients.** Lay a synth ambient over any world, or listen to the ambient alone.
- **Studio.** Tune any world live: six mood weights on a radar, time of day, nature and ambient
  layers, space, events and expert controls. Save your own worlds. Or let iridium generate a new
  random one, or evolve on its own every few minutes.
- **Time of day from the clock**: dawn, day, dusk and night follow sunrise and sunset at your
  location.
- **Lives in the tray**: play, pause and world switching from the tray menu, a compact
  always-on-top mini player, sleep timer, start/stop schedule, autostart with Windows. On macOS the icon is in the menu bar
  and a Dock click brings the window back.
- **Calm by default**: full screen with the scene only, a still-image mode and reduced motion.
- **English and Russian** interface.
- **Private and offline.** No account, no telemetry. The only network request the app ever makes
  is the optional resource update check that you configure yourself.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/worlds.jpg" alt="Worlds catalogue"></td>
    <td width="50%"><img src="docs/screenshots/studio.jpg" alt="World studio"></td>
  </tr>
  <tr>
    <td align="center"><sub>Worlds: collections, tags, search, favourites</sub></td>
    <td align="center"><sub>Studio: live tuning of any world</sub></td>
  </tr>
</table>

<p align="center"><img src="docs/screenshots/mini-player.jpg" alt="Compact player" width="380"></p>

## Optional pack of third-party recordings

Some worlds (Lake at dawn, Taiga, Nightingale night, Steppe at noon and others) need extra
recordings from the AuExtra packs of Aura. We attach them as `auextra.irdpak` to a
[separate release](https://github.com/DuoHuman/iridium/releases/tag/sound-pack-auextra-v1).
**It is not ours and not MIT**: the rights belong to the authors and DuoHuman claims none, and we
remove the file when a rights holder asks. Read [THIRD_PARTY_SOUNDS.md](THIRD_PARTY_SOUNDS.md).
iridium works without it.

## Install

Download from the [releases page](https://github.com/progressionnetwork/iridium-releases/releases)
(site: [iridium.duohuman.ai](https://iridium.duohuman.ai/en/download)). Both builds include the
sounds and artwork, so they work right away.

- **Windows 10 or 11, x64**: `iridium_<version>_x64.zip`. Unpack it and run `iridium.exe`.
- **macOS, Apple silicon**: `iridium_<version>_macos_arm64.dmg`. Open it, drag iridium to
  Applications and start it. The app is signed with a Developer ID and notarized by Apple. It does
  not run on Intel Macs. Tested on macOS 26 only. Not available on macOS yet: start at login,
  sleep or shut down when a timer ends, and the single-instance check.

## Build from source

You need [Rust](https://rustup.rs) (stable) and the Windows MSVC toolchain, or Xcode command line
tools on macOS.

```
git clone https://github.com/DuoHuman/iridium
cd iridium
cargo run --release
```

The binary is `dhvibe`. A source checkout is complete: the nature sounds are in `assets/sounds/`
and are read as loose files (developer mode), the covers are in `assets/covers/`. Release builds
use the same sounds packed into an encrypted `core.irdpak`, which is attached to the
[releases](https://github.com/DuoHuman/iridium/releases) of this repository; drop it into
`assets/` to try the packed form. You can also:

- put your own sounds into the folders listed under *Settings → My sounds*, or
- point *Settings → Resources* at a manifest of your own packs (`vibe-pack` builds them).

Useful commands:

```
cargo test --workspace                         # tests
python tools/gen_po.py                         # regenerate the Russian catalogue after editing @tr() strings
IRIDIUM_DATA_DIR=<empty dir> cargo run --release -- --shot <out dir>   # screenshots of every screen
cargo run --release -p vibe-engine --bin vibe-play -- --render out.wav --secs 60   # offline WAV render, no sound device
```

`IRIDIUM_DATA_DIR` keeps a development run away from your real settings.

## Repository layout

```
crates/vibe-engine/   audio engine (synthesis, scenes, mixer, resource packs), no UI
src/                  the application: Slint UI, tray, schedule, settings
ui/                   Slint views and the design tokens (ui/theme.slint)
lang/ru/              Russian translation
assets/               world, preset and ambient manifests, covers, icon
tools/                translation and sound generation helpers
docs/ARCHITECTURE.md  how it is put together
```

## Contributing

Bug reports, translations and pull requests are welcome, see [CONTRIBUTING.md](CONTRIBUTING.md).

## DuoHuman

iridium is made by [DuoHuman](https://duohuman.ai). Now and then the app shows a small slideshow
about DuoHuman AI products ([LogAgent](https://logagent.duohuman.ai/),
[Pulse](https://pulse.duohuman.ai/en), [SpaceMonitor](https://spacemonitor.duohuman.ai/en) and
DuoHuman itself) with links to their sites and videos. It first appears after an hour of
listening, then rarely (at most twice per run), and can be closed after five seconds. The same
link is in the tray menu. If you fork iridium, see `Promo` and `PRODUCTS` in `src/app.rs` to
change or remove it.

<p align="center"><img src="docs/screenshots/products-banner.jpg" alt="DuoHuman AI products banner" width="620"></p>

## Licence

MIT, see [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md): the code, the artwork and the sounds are
open; the product screenshots in the banner and third-party sound packs are not.
