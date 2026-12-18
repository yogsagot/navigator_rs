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
- Widget tree: an arena (`navkit::widget::Tree`) keyed by `WidgetId`. Shared state (geometry, style, visibility,
  parent) is reactive, in a `Copy` `Geometry` (`tree.geometry(id)`; `tree.frame(id)` is a plain snapshot); a widget's
  own state is a `Box<dyn Widget>`, reached with `tree.get/get_mut::<T>(id)`. Widgets paint from `0, 0` into a
  `&mut dyn Surface` (a `View` clipped to their area); positions are relative to the parent.
- Styles (`navkit::stylesheet`, `.nss`): a widget's `style` is a `Computed` cascade -- parent style, the governing sheet
  (the nearest `Geometry::set_stylesheet` up the tree, else `Tree::set_stylesheet` / `Application::with_stylesheet`),
  then `inline_style`. A widget that paints parts keeps its `Geometry` for `part_style`. A non-default `Frame::style` at
  creation becomes the inline style. Type selectors match `Widget::type_names()` (default: the struct's name; `Widget`
  always matches); `:state` matches only states registered with `Geometry::add_state`. Parsed by hand, no regex.
  Python's application subclass becomes an implementation of `navkit::Hooks`.

## Progress

Last ported Python commit: `b388e1606` "moved nav.py entry to navigator/__main__.py" (no Rust counterpart). Next: `dba2f6223` "DOS Navigator palettes transformed to .nss theme files".

## Commands

- `cargo build --workspace`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace`
- Run: `cargo run -p navigator --bin nav -- [LEFT_DIR] [RIGHT_DIR]` (F10, Ctrl+Q or Alt+X quits)
- One test file: `cargo test -p navkit --test test_screen`; one test: `... --test test_screen only_changed_cells_are_emitted`;
  navigator's: `cargo test -p navigator`

## Testing

Python's `tests/test_X.py` is `navkit/tests/test_X.rs` (one integration test per file); `test_nav.py` is
`navigator/src/tests.rs`. `conftest.py` is `navkit::testing`, behind the `testing` feature (navkit turns it on for its
own tests by depending on itself; navigator in its dev-dependencies):

- `FakeTerminal` implements `TerminalDevice` and records one `frames` entry per flush; clones share the record, so a
  test keeps one to inspect after the run. `frames.len()` counts repaints that wrote output, a `RecordingWidget`'s
  `renders` counts render passes: an unchanged frame renders but writes nothing.
- `run_app(&mut app, actions)` runs the app on a current-thread runtime, applying each `Action` (an event, a batch of
  events posted together, or a closure run on the loop with `&mut AppContext`) with a 20ms pause after each, then
  exits; a 5s timeout fails a stuck loop. Closures must be `Send` (they go through the loop's queue): share state
  with `Arc<Mutex<_>>`.
- A Python application subclass in a test becomes a small `Hooks` struct; read its state afterwards through
  `app.hooks`.
- Reactive state (`navkit::reactive`) is thread-local, so each test has its own runtime. A test driving a model without
  an application calls `settle()` (flushes effects, as the loop does per batch); `Action::now` runs a non-`Send`
  closure from the driver, outside the loop.

crossterm decodes input, so `test_input_parser.py` became `test_input.rs`: it feeds `from_crossterm` the event crossterm
produces for each byte sequence (crossterm's parser is private). For what a fake cannot cover -- raw mode, real
escape output, the real parser -- drive `nav` on a pty against the Python code at the same commit, comparing text
and cell attributes (pyte from the Python venv). Python's application is `navigator/__main__.py` from `b388e1606` on
(run `python -m navigator` from an export of that commit; `nav.py` before it), the counterpart of `navigator/src/main.rs`.
