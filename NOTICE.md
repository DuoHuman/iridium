# Notices

## What the MIT licence covers

Everything in this repository except the items listed under "Not covered" below, in particular:

- the **source code** (`src/`, `ui/`, `crates/`, `tools/`, `build.rs`, the `.toml` manifests and
  the translations in `lang/`);
- the **artwork** in `assets/covers/` and the icon `assets/icon.png`, generated with OpenAI
  image models and released by DuoHuman under the MIT licence together with the code;
- the **sounds** in `assets/sounds/`, generated with the ElevenLabs Sound Effects API
  (`tools/gen_primitives.py`; the prompts are in `assets/primitives.toml` and in the `.json`
  next to each file) and released by DuoHuman under the MIT licence together with the code.

The encrypted `*.irdpak` sound pack attached to the releases is the same sounds in the app's
packaging format (see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)); it carries the same licence.

## Not covered

- **Product screenshots** in `ui/promo/` (the DuoHuman AI products banner) show the apps
  LogAgent, Pulse and SpaceMonitor. © DuoHuman, all rights reserved; included only so that the
  banner can be built.
- **`auextra.irdpak`**, a pack of third-party recordings (AuExtra, from the Aura application), is
  attached to a separate release and is not licensed by DuoHuman at all. Read
  [THIRD_PARTY_SOUNDS.md](THIRD_PARTY_SOUNDS.md): the rights belong to the authors, and we remove
  the file on request.
- Other **third-party user sound packs** that the app can map into its categories
  (`assets/packs.toml`) are never included and keep their authors' licences.
- The names "DuoHuman", "iridium", "LogAgent", "Pulse", "SpaceMonitor" and their logos are
  trademarks of DuoHuman. If you fork iridium and redistribute it, please use another name.

## Third-party components

- **Inter** typeface, SIL Open Font License 1.1 (`ui/fonts/Inter-OFL.txt`).
- **Slint** (user interface toolkit), used under the Slint Royalty-free License 2.0. Slint
  requires an attribution; iridium shows it under Settings → About.
- Rust crates listed in `Cargo.lock`, each under its own licence (MIT / Apache-2.0 for the large
  majority). Run `cargo tree` for the full list.
