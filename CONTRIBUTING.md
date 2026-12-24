# Contributing

Thanks for looking. iridium is a small desktop application for Windows and macOS (Apple silicon); changes are welcome.

## Before you start

- Windows 10/11 or macOS, Rust (stable, 2021 edition). `cargo build` and `cargo test` run on the
  whole workspace; there is no other tooling to install.
- Open an issue first for anything bigger than a bug fix, so we agree on the direction.

## Rules the code follows

- **No `unwrap()`, `expect()` or `panic!()` in production code.** Return a `Result` (errors
  use `thiserror`). Tests may unwrap.
- **No hard-coded user-visible text.** UI strings are `@tr("…")` in `ui/*.slint`, Rust strings
  live in `src/strings.rs`; English and Russian are both required. After changing `@tr()`
  strings run `python tools/gen_po.py`; the test `slint_tr_strings_are_translated` fails
  when a Russian translation is missing.
- **New logic comes with a test** (unit tests sit next to the code).
- `unsafe` only around platform calls (Win32, and the Objective-C runtime in `src/reopen.rs` on
  macOS), wrapped in a safe function. Platform code sits behind `#[cfg(target_os = ...)]`.
- `cargo fmt` (see `rustfmt.toml`) and no new `cargo clippy` warnings.

## Checks

```
cargo test --workspace
python tools/gen_po.py        # only after changing @tr() strings
```

The `spec://vibe#…` markers in comments point to the design notes summarised in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Commits

Short imperative subject (`fix(audio): …`, `feat(ui): …`). One logical change per commit.
