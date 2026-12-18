# CLAUDE.md

Navigator ported from Python to Rust, to find out whether the port is feasible.

## Porting rules

- Source: the Python project at `/home/juris/development/navigator` (packages `navkit`, `navml`, `navigator`).
- Port **one Python commit at a time**, oldest first (`git log --reverse` there). After each step: build, clippy,
  tests, and a comparison on a pty against the Python code at that commit. Then stop for review. Commit only when
  asked.
- Do not port translations or documentation (docs, help pages, README): they already exist.
- Keep the same layering: `navkit` (terminal core) ← `navml` (markup and widgets) ← `navigator` (the `nav` binary).
  Dependencies point one way only. The `navml` crate is added at the first Python commit that puts code in `navml/`.
- Allowed crates where std falls short: crossterm (raw mode, size, input decoding), tokio (event loop), unicode-width,
  slotmap, compact_str. Escape sequences that are written out stay hand-written, as in Python.
- Widget tree: an arena (`navkit::widget::Tree`) keyed by `WidgetId`. Shared state (geometry, style, visibility)
  lives in `Frame`; a widget's own state is a `Box<dyn Widget>`, reached with `tree.get/get_mut::<T>(id)`.
  Python's application subclass becomes an implementation of `navkit::Hooks`.

## Progress

Last ported Python commit: `1fe8d7e6e` "navkit core". Next: `781c276d0` "tests".

## Commands

- `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`
- Run: `cargo run -p navigator --bin nav -- [LEFT_DIR] [RIGHT_DIR]` (F10 or Ctrl+Q quits)
