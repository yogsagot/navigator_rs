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
  slotmap, compact_str, vt100 (the console's VT emulator, as Python added pyte), libc (pty calls), rusqlite (with
  `bundled`, SQLite compiled in, as Python's `sqlite3`; only behind navkit's opt-in `database` feature). Escape sequences
  that are written out stay hand-written, as in Python.
- Widget tree: an arena (`navkit::widget::Tree`) keyed by `WidgetId`. Shared state (geometry, style, visibility,
  parent) is reactive, in a `Copy` `Geometry` (`tree.geometry(id)`; `tree.frame(id)` is a plain snapshot); a widget's
  own state is a `Box<dyn Widget>`, reached with `tree.get/get_mut::<T>(id)`. Widgets paint from `0, 0` into a
  `&mut dyn Surface` (a `View` clipped to their area); positions are relative to the parent.
- Styles (`navkit::stylesheet`, `.nss`): a widget's `style` is a `Computed` cascade -- parent style, the governing sheet
  (the nearest `Geometry::set_stylesheet` up the tree, else `Tree::set_stylesheet` / `Application::with_stylesheet`),
  then `inline_style`. `Geometry::stylesheet` is the sheet a widget *brings* (assigned, like `Tree::stylesheet`);
  `Geometry::effective_stylesheet` the one it *resolves against* (derived). `check_declarations(text, line, filename)`
  reads a declaration set for grammar alone, passing over an unresolved `$name` -- what a generator asks of a markup
  `style:` block before any sheet exists. A widget that paints parts keeps its `Geometry` for `part_style`. A non-default `Frame::style` at
  creation becomes the inline style. Type selectors match `Widget::type_names()` (default: the struct's name; `Widget`
  always matches); `:state` matches only states registered with `Geometry::add_state`. Parsed by hand, no regex.
  Python's application subclass becomes an implementation of `navkit::Hooks`. A declaration that is not a `Style`
  field is a `const StyleProperty` beside the widget that reads it (`Panel::ICONS =
  StyleProperty::keyword("icons", "auto", &["auto", "none"])`): name, default and vocabulary, the type being the
  default's own; `Geometry::property` reads it, and the parser refuses an undeclared name or a value outside the
  vocabulary with its `.nss` line, in Python's words. Python registers one when its class is defined; Rust has no such
  moment, so `StyleProperty::register` runs before a sheet naming it is parsed (`load_scheme` registers
  `Panel::ICONS`), and navkit's own `widget::BORDER` is registered from the start. `register_property` is the bare
  form, for a key nothing declares.
- Handlers are asynchronous, as Python's `async def on_*` are (the user chose the faithful port). `Hooks` uses native
  `async fn` (one implementor, never `dyn`); `Widget`'s `on_key`/`on_mouse_click`/`on_custom_event` return `Handled<'a>` (a
  boxed local future, since `dyn Widget` cannot have native `async fn`) -- `Box::pin(async move { .. })`, or
  `handled(bool)` when there is nothing to await. Python's refusal of a synchronous `on_*` (at class creation, and when
  an assigned one is called) is the return type's, shown by `compile_fail` examples on `Handled`. `dispatch_key`,
  `dispatch_mouse` and `emit` are awaited; the loop awaits each event, and frames are still painted only between
  batches. A test calling one directly wraps it in `navkit::testing::awaited` (Python's conftest `awaited`); an
  `Action::call` stays synchronous.
- Signals (`Tree::emit`): a widget's own event is a `CustomEvent` (`Any + Debug`; `handler()` derives Python's `on_*`
  name from the type's name, `navkit::events::handler_name`) and walks *up* from the widget that raised it, stopping at
  the first claim. Rust cannot look a method up by name, so each widget gets every emitted event in
  `Widget::on_custom_event` and tells them apart with `downcast_ref`; Python's instance-assigned handler (what markup
  compiles to) is `Tree::set_handler::<E, _>(id, |tree, event| ..)`, which shadows `on_custom_event` for that type and
  gets the tree, as it closes over ids. A widget whose own method runs is out of the tree while it does, so it emits
  with `Widget::emit(id, tree, event)` (itself first, then `Tree::emit_above`). Python's walk ends at the application;
  a widget here has only the tree, so an unclaimed event from the displayed root is queued and `Hooks::on_custom_event`
  hears it once the dispatch returns, before the next frame (`emit` returns the tree's answer, not the
  application's). Python's `else` branch for an unknown posted event is `Event::Custom(Posted)` reaching the same hook
  after `on_event`. What a widget emits is `Widget::emits() -> Vec<EventType>` (`EventType::of::<E>()`), read through
  `navkit::events::emitted(&dyn Widget)`, which unions down `Widget::base()` -- the embedded base component, Rust's
  stand-in for the MRO (`Button` returns its `Control`; `Widget::base_mut` is the same walk for `&mut`, and
  `navkit::widget::find`/`find_mut::<T>` search it). navkit declares only the events it raises; navml's
  `Button` declares `ClickEvent` beside it and emits it from one `press(id, tree)` that Enter, Space and a left press
  share, unless the button is `inert`. The input events (`KeyEvent`, `MouseClickEvent`, `DoubleClickEvent`) are
  `CustomEvent`s too, so `set_handler::<KeyEvent, _>` gives one widget its own `on_key` (Python's assigned
  `widget.on_key`, what a markup `on_key:` line compiles to); `offer_key`/`offer_mouse` try it before the method.
- Focus, mounting and modals live on the `Tree`, where Python keeps them on the `Application`: a widget reaches only the
  tree. `Tree::focused`/`set_focused` (unpoliced), `focus` (checked: `Geometry::can_focus`, visible, under the root,
  inside the modal), `focusable`, `focus_next`, `focus_path`; `Geometry::is_focused` backs a built-in `:focused` state
  that needs no `add_state`. `dispatch_key` walks the focus path, so **with nothing focused only the widget dispatched on
  (the root, or the modal) gets a key**. Mounted means under the root: `set_root`/`add`/`remove` run the walks
  (`Widget::mounted`/`unmounting`: synchronous, eventless, not `on_*` -- they run from `add`, which a constructor
  calls; parents first / children first); `AppContext::set_root` lays out before mounting
  (`Tree::replace_root`), and `with_terminal` only re-lays out. Python's `effect(obj, ..)` + `dispose_effects(obj)` is
  `Tree::effect(id, ..)`, disposed on unmount, so a removable widget registers effects in `mounted`. `Geometry::modal`
  pushes onto `Tree::modal()` when mounted; the application sends keys to the modal and routes the mouse into it only
  (`Tree::offset`); `Tree::overlay` panics without a root, as Python raises. `Widget::cursor_position` places the
  terminal's own cursor for the head of the focus path (`Application::cursor`, `place_cursor`, shape from
  `widget::CARET`, registered from the start like `BORDER`; the restore resets DECSCUSR). `Application::background()`
  is the root's style unless `with_background` gave one. A widget that must quit calls `Tree::exit()`, which the loop
  turns into `AppContext::exit` -- Python's `self.application.exit()`.
- Double-click: the application's `ClickTracker` (clockless, told the seconds; `DOUBLE_CLICK_TIMEOUT` 0.4,
  `Application::with_double_click`, 0 off) counts every press before delivery, and the second raises
  `Event::DoubleClick(DoubleClickEvent)` inline through `handle`, so `on_event` sees it. Python's `DoubleClickEvent`
  subclasses `MouseClickEvent` (the mouse type, named for the `on_mouse_click` the derivation rule gives it -- a
  drag and a wheel notch included) and one walk finds its handler by name; here it is a newtype that derefs to the press, and
  `Tree::dispatch_mouse` is generic over `PointerEvent` (both implement it), which offers each kind to its own method --
  `Widget::on_double_click`, `Hooks::on_double_click`, declining by default. The run resets on a wheel, a resize, and
  a modal opening or closing; the modal stack is the tree's, so the application compares `Tree::modal_changes()`
  before counting a press rather than being called from the push and pop.
- What the terminal supports is a `TerminalInfo` (`navkit::capabilities`), fixed when the `Terminal` is made
  (`TerminalDevice::info`; detected from `TERM`, `COLORTERM`, `NO_COLOR`, `NAVKIT_COLORS`). `render_diff(previous,
  current, Some(&info))` is the only place a colour is quantised; `None` emits what the styles say. `Terminal` gates
  the alternate screen, mouse, bracketed paste and title on it, and so does the panic hook. `Terminal::with_output`
  writes into any `Write` (never a tty), which is how its escapes are tested; `FakeTerminal` claims `FULL`.
  `TerminalInfo::palette` pins what an index means (`VGA_PALETTE`; `NAVKIT_PALETTE` overrides the caller): navkit
  leaves it unset, `nav` pins it unless `--palette terminal`. `Terminal::reprogramming_palette` (opt-in,
  `--reprogram-palette`) rewrites the sixteen registers with OSC 4 and resets them with OSC 104 on stop.
- Glyphs: `TerminalInfo::glyphs` is a tier (`navkit::glyphs::GLYPHS_ASCII` < `GLYPHS_UNICODE` < `GLYPHS_NERD`),
  detected from the locale and the few emulators that bundle a Nerd Font, `NAVKIT_GLYPHS` overriding and `--glyphs`
  outranking that. The `Tree` carries it (`Tree::set_glyphs`, set by the application from its terminal) and a widget
  reads it with `Geometry::glyphs()`; `Geometry::box_charset` resolves the sheet's `border` against it (`box_charset_of` for a widget that declared
  `BORDER.with_default(..)`), and
  `draw_box` takes the six characters. One known difference: Python's interpreter coerces a `C` locale to
  `LC_CTYPE=C.UTF-8` (PEP 538) before detection runs, so under `LANG=C` Python draws Unicode where Rust draws ASCII.
  The widget library's vocabularies sit beside the box sets as char arrays: `joins` (`BoxJoins`, five tees keyed by
  the *frame's* name, read by `Geometry::box_joins` off the same `border`), `scrollbar` (`ScrollbarChars`, six) and
  `marks` (`Marks`, four); each degrades to ASCII below `GLYPHS_UNICODE` and a Nerd Font changes none of them.
- Parts are declared (Python's `parts` class attribute): `Widget::parts() -> &'static [&'static str]`, unioned down
  `Widget::base()` by `navkit::stylesheet::parts_of` as `emitted` does, recorded on the `Geometry` at insert
  (`Geometry::set_parts`, beside the type names; a test building a widget by hand copies both), and
  `Geometry::part_style` **panics** on an undeclared name -- Python's `LookupError` at the first paint, naming the widget
  and what it declares. The parser cannot check a `::part` (a selector names a type it may not know), so nav's tests
  hold the shipped sheet's parts against its widgets.
- `spawn` (Python's `Application.spawn`/`Widget.spawn`): a handler that awaits holds the loop's only consumer, so work
  that waits for input is spawned. `navkit::tasks::Tasks`, owned by the `Tree` (a widget reaches only the tree):
  `Tree::spawn`/`AppContext::spawn` return a tokio `JoinHandle` or `SpawnError` when no application runs. The loop runs
  inside a `LocalSet` (`run_async`), so tasks need not be `Send` and may hold reactive handles; one that needs the tree
  asks with `Waker::call`. Tasks are held as `AbortHandle`s, forgotten when finished (`tasks().len()`), aborted and
  dropped with the set before `on_stop` (a guard in a task runs then); a panicking task stops the loop and the panic
  carries on after the terminal is restored. `Tree::focus_cell()` is a read-only `Computed` of the focus, for a
  binding that cannot hold the tree.
- Ctrl+O: `navkit::console::ConsoleScreen` wraps a `vt100::Parser` (Python's pyte) and mirrors it into a
  `ScreenBuffer` that `Surface::blit` copies by rows; `color_of` folds a triple equal to one of the sixteen back onto
  its index, as pyte's hex lookup did. `navkit::process::PtyProcess` runs a child on a pty (libc `openpty`, `setsid` +
  `TIOCSCTTY` in `pre_exec`) and reads it on a thread that hands output and exit to the loop through `Waker::call`, so
  its handlers get `&mut AppContext`. `encode_key` turns a `KeyEvent` back into bytes.
- navml: `.nml` compiles at build time, as the themes do -- a `build.rs` turns each
  file into Rust source in `OUT_DIR` that is `include!`d beside its hand-written handlers. Property expressions in a
  Rust `.nml` are written in **Rust syntax**, not Python's; the generator only tokenises them and rewrites free names
  (an id to its `WidgetId` field, a reactive read to `.get()`), so Rust `.nml` files are not shared with Python.
  Python's `navkit.reactive.declarations(cls)` (a class's reactive attributes, writable vs computed) is not ported:
  `Computed` has no `bind`/`set`, so a binding to a computed target already fails at `cargo build`. Likewise Python's
  run-time check of a write against the declaration's annotation (`ReactiveTypeError`, `runtime_type`, `UNKNOWN`) is
  not ported: `Reactive<T>::set` takes a `T`, so the compiler refuses what Python refuses at run time (a
  `compile_fail` doc test on `Reactive` shows it). So a markup `property` needs a type: a literal implies one (`""` a
  `String`, `12` an `i32` or its suffix's type, `1.5` an `f64`, `true` a `bool`, `'x'` a `char`), `Type = value`
  spells it (`property entries: Vec<String> = Vec::new()`), and a value that reads one attribute and nothing else
  takes that attribute's type; anything else is refused at its line.
- The toolchain is the crate **`navml-build`** (Python's `python -m navml build`), which navml's `build.rs` runs and
  navml re-exports (`navml::parser`, `navml::MarkupError`): `parser` -> `resolve` -> `checks` -> `generator`, joined
  by `build::generate_directory(source, out, roots)` (every `.nml` under `source`, ordered by its imports -- a cycle is
  refused -- into `out` at the same relative path as `<stem>_nml.rs`, replaced by a rename and only when it changed).
  Python imports what a document names and asks the classes; a build script cannot, so `resolve` **reads**: a `Root`
  says which first segments (`crate`, `navml`) mean which `src` directory and how generated code spells that crate
  (`crate`, or `::navml` from navml's test fixtures); a `use` path is followed to the module's `.nml` (what markup
  declares) and its `.rs`, read by `source` with a hand-written tokenizer (`lexer`) -- struct fields (`Reactive<T>`,
  `Computed<T>` or plain), methods (async or not, and which trait), `fn emits`' `EventType::of::<X>()`, `fn insert`'s
  parameters, `const X: StyleProperty` -- following a `pub use` re-export. Every widget has
  `navkit::widget::GEOMETRY_FIELDS` (the `Geometry` cells with their types, held to the struct by a test) and navkit's
  `border`/`caret`. A path into any other crate is an unknown widget, left to rustc. Every import is read up front, as
  Python's import block runs, so every event it declares is live for a handler line. `expression` rewrites free names
  (`self`/`root`/`parent`/an id/an own attribute) through a callback, keeping closure, `let`, `for` and match-arm
  bindings. Generated code: every child is inserted first, then the `Copy` handles every `move ||` binding captures
  (`_<id>_geometry`, `_<id>_<attribute>`), then each widget's lines -- a literal `.set(..)`, a read `.bind(move ||
  ..)`, a plain field assigned through `tree.get_mut`; an alias is the target's own cell handle (Python's `_alias`
  descriptor is not ported: there is one cell); a `style_property` a `StyleProperty` const registered by `build`; an
  `event` a unit struct beside the component, with `<Name>Markup::emits()`; a `style:` block one `inline_style`; a
  handler line a `set_handler` closure returning true, taking the component out of the tree when it calls or writes
  `root`'s. The event type of a handler line is the child's emitted one by handler name, else the one live event
  answering it (navkit's input events, and every component read); two are refused. Not ported: Python's `.pyi`
  stubs, the command, `--check` and the refusal to overwrite a foreign file (nothing generated is checked in).
- The `.nml` parser is `navml::parser` (`parse(text, filename)`, `parse_file`, `imports_of`), its one error
  `navml::MarkupError` (`file:line: message`; line 0 only when the file cannot be read). It resolves nothing a
  document names -- every check a document can fail on its own is the parser's, every check needing what an imported
  component is belongs to the generator -- and it uses only std and navkit's `parse_value` (for `style_property`), so a
  `build.rs` can run it. A root block's `property`/`style property`/`alias`/`event` lines are `Directive`s, named apart
  from navkit's `Declarations`. Python's lexical rules hold (spaces only; a line continues only inside brackets, and a string
  closes on its line; `#` is a comment before a space, an end of line or `:`; `#:` runs become `doc`). The import
  block is Rust `use` lines (a glob, a reserved name and a missing `;` are refused; groups, `self`, `as`, `as _`
  read). Python checks expressions with `ast`; no allowed crate parses Rust, so `check_expression`/`check_statement`
  tokenise them and refuse what a document can get wrong alone: brackets closed by the wrong kind, an open string, a
  dangling operator at either end, a top-level `;` (a handler is one statement), and any `//` or `/*` comment, which
  would swallow what the generator writes after the value on its line. Anything subtler is rustc's, at the cited line.
- navml's two halves (Python's import hook, `navml/_merge.py`, rebases the hand-written class onto the generated
  one) are joined by **composition**: the generated `<name>_nml.rs`, `include!`d as its own module (`mod button_nml`
  inside `widgets/dialog/button/button.rs`, re-exporting `ButtonMarkup`), declares
  `<Name>Markup` -- the declared properties, child ids, the component's `Geometry`, `TYPE_NAMES`, a `build(tree, id,
  geometry)` that makes and binds the children under `id`, and implements `navml::component::Component` (Python's
  shared base class `navml/component.py`: `SOURCE`, the `.nml` it came from, and the size-only `layout`, which does
  not cascade into children the markup placed; `TYPE_NAMES` ends with `"Component"`, so `Component { }` matches every
  markup-built widget and no Rust-only one). Python's base also takes declared properties as constructor keywords;
  Rust needs no counterpart, since `insert` does not mount and a property set before `Tree::add` is in place for
  `mounted`. A widget markup constructs needs nothing but `insert(tree, frame)` (nav's `Panel::insert` lists `.`
  until a path is set). The hand-written `<name>.rs` owns
  `struct <Name> { markup: <Name>Markup, .. }`, `Deref`s to it, implements `Widget` (delegating `layout`, returning
  `TYPE_NAMES`), and calls `build` first, so ids are live from its next line. Markup only: the generated file also
  emits the component (`field`, an inline module in `widgets/dialog/field/mod.rs`). Rust only: a plain `Widget` (`spacer`). A
  derived component's markup part embeds the base *component* (`DialogMarkup { base: Modal, .. }`), so the
  base's tree is built first and `TYPE_NAMES` lists both; inherited behaviour is called through `base` explicitly.
  Components are made with `Tree::insert_building` (the node exists, widget-less, while `build` runs). Every component
  offers `insert(tree, frame)`. A document opens with Rust `use` lines (`use crate::widgets::dialog::label::Label;`), copied
  into the generated module verbatim -- its own module, so they cannot collide with the hand-written half's -- and
  writes a bare `Button:` to extend `Widget`; the generator binds no names of its own (full `::navkit::` paths, where
  Python underscores `_bind`, `_Widget`), so there is no reserved word. Tests check the two halves' imports agree and
  every `// x.nml:N` reference lands on a real line. Python's lazy re-exports have no counterpart. Python's guards
  and loader have no counterpart -- each failure is a compile error --
  and a component cannot change shape without its hand-written half changing. Generated code spells paths in full so
  it cannot collide with the including module's `use`s; `parent` in a child block resolves statically to the
  component (in the root block it is refused: nothing outside the document can be read while it is built). Every
  component offers `build(tree, id, geometry)` -- a derived markup-only one calls its base's -- and `insert(tree,
  frame)`; `Button::with_text` sets the text after. The shapes: `Spacer` and `Control` Rust only, `Field` markup only and derived from the Rust-only `HorizontalLayout` (`pub mod
  field { include!(..) }` in `widgets/dialog/field/mod.rs`), `StaticText`/`Modal`/`Window`/`ScrollBar` both, `Dialog` both and
  derived from `Modal`, `Manager` (nav) both and derived from `Window`, `Desktop` Rust only, `Label`/`Button`/`InputLine`/`ListViewer` both and derived from the Rust-only `Control`
  (`Label(Control):`; Label's hand-written `build` calls `Control::build_accepting(.., false)`, since
  `accepts_focus` is a fact about the kind of control, and each binds `base.shortcut_text` -- Python's overridable
  `caption` property, renamed because `Button` has a child whose id is `caption`), `Cluster` Rust only and derived from
  `Control`, `CheckBoxes`/`RadioButtons` Rust only and derived from `Cluster`. A Rust-only base needs only `build(tree,
  id, geometry)`. `Control` binds `can_focus` to `accepts_focus && !inert` (`disabled` is the geometry's since `026ab9eac`), holds
  `shortcut_text`, the `shortcut` computed from `parse_shortcut` (`~A~`, `~~`), `shortcut_match`, and focuses on a left
  press without claiming it (`press_focus`). `Label::selected` is a bound `Reactive` registered as the `selected` state
  (a state must be a `Reactive`). `Button`, `Dialog` and `Label` compose `StaticText` (plain text, `wrap`,
  `draw_caption`/`wrapped` beside it); `Field` is a `Label` linked to an `InputLine` (`alias value: entry.value`). navml's `tests/markup/panel.nml` clicks a `StaticText`, since a `Label` now has its own
  `on_mouse_click` and an assignment may not replace a method. `tests/test_widgets.rs` (Python's `test_widgets.py`)
  paints every widget, its list held to the `widgets/` directories in place of Python's `__all__`. A
  markup-only component derived from another delegates every `Widget` method and `base()` to it. A test checks every
  `.nml` under `src/widgets` is generated into `OUT_DIR` and nothing generated is checked in; the crate package carries
  the `.nml` files, which its build script reads.
- **A component is a directory** (Python's `09cfcb6d0`), in navml and in nav alike: `widgets/dialog/button/` holds
  `button.nml`, `button.rs` and a `mod.rs` that is a doc line, `#[allow(clippy::module_inception)] pub mod button;` and
  a `pub use` of what the component publishes (`Button`, `ButtonMarkup`, `ClickEvent`), so every `use
  crate::widgets::dialog::button::Button` line names the directory. The files repeat the directory's name (everything navml prints is
  a bare filename), so the inner module repeats it too, which is what `module_inception` is allowed for. Every
  component gets one, Rust-only ones included. The generated half lands at the same relative path,
  `OUT_DIR/widgets/dialog/button/button_nml.rs`, and event types are spelled where they are declared
  (`crate::widgets::dialog::button::button::ClickEvent`), so the inner module is `pub`. The resolver needed no new rule to
  follow `mod.rs`'s re-export (ordering included), but it **never reads a flat `button.nml` beside a `button/mod.rs`**:
  that file is stale, and Python's finder likewise refuses to claim a package. Python's `register` walk and its
  `_forget` eviction have no counterpart (one `Root` covers every depth; a `Resolver` lives for one build). The flat
  shape stays legal: navml-build's `Crate` test fixture is flat on purpose, with a nested section of its own. Tests
  reach shipped files through one `shipped(stem, suffix)`/`widget(name)` helper per file. nav's `manager/panel/mod.rs` and
  `manager/manager/mod.rs` re-export a second name only the tests read, `#[cfg_attr(not(test), allow(unused_imports))]`.
- A child's event reaches the hand-written half as `on_<id>_<event>` (navml's `Dialog`, the fifth component). Python's
  generated base declares a declining stub per (id'd child, emitted event) that the hand-written class overrides;
  Rust's is a generated trait with default methods (`DialogEvents`, `async fn on_ok_click(&mut self, id, tree,
  event) -> bool { false }`) that the hand-written half implements, overriding only what it names. `build` assigns
  each child a `set_handler` that lifts the node's widget out (`Tree::lift_widget`, back with `restore_widget`), finds
  the component in it with `navkit::widget::find_mut::<super::Dialog>` -- so a derived component embedding a `Dialog`
  (nav's `MkdirDialog`) is reached too -- and calls the trait method: the one place the generated half names the
  hand-written one. **The generator reads every `on_<a>_<b>` method of the hand-written half as such a handler** and
  refuses one whose `<a>` is no id, so a method that is not one is named otherwise (`Modal::shortcut_key`). An
  explicit `on_click: root.show_info(event).await` line suppresses that child's stub; `root` is the taken component
  and the generated handler returns true. The event's type is spelled as a full path beside the component that
  declares it (`crate::widgets::dialog::button::ClickEvent`), learnt by reading that component's `fn emits`. A markup-only
  component's stubs are implemented by the generated `impl <Name>Events for <Name> {}`.
- Packaging (Python's PyPI step, here crates.io): the `nav` package is **`navigator-fm`** -- plain `navigator` is taken
  on crates.io as it was on PyPI -- while its directory stays `navigator/` and its binary `nav`. `navkit` and `navml` are
  publishable too, and so is `navml-build` (each workspace dependency carries a version beside its path; the release
  publishes navkit, navml-build, navml, navigator-fm in that order); `palconv` is `publish = false`. Versions are 0.0.x
  placeholders until the first real release keeps 0.1.0. Python's `navfm` alias has no counterpart: a crate cannot
  make `cargo install navfm` install another crate's binary. Verify with `cargo publish --workspace --dry-run` and by
  `cargo install --path navigator --root <tmp>` then `nav --list-themes` from outside the checkout. The version is
  written once, in the workspace `Cargo.toml`; `nav --version` prints it (`CARGO_PKG_VERSION`) and the running
  executable's path, since several copies may be installed and PATH picks one.
- `.deb`/`.rpm` (`packaging/linux/`): `NFPM=/path/to/nfpm packaging/linux/build.sh` builds `nav` in release mode,
  stages it under `build/` (gitignored), asserts it lists all eleven themes and links only what `nfpm.yaml` declares
  (glibc, libgcc_s), then packages both formats from the one `nfpm.yaml`. A native binary, so per architecture
  (`NAV_ARCH`, Go's names) where Python's is `noarch`; no launcher script, no install scripts, nothing vendored.
  `build.sh` names a missing `cargo` or `nfpm` before building anything. Python's release also had to `pip install
  packaging` for its version mapping; `tools/native-version` (std only, the port of `native_version.py`, built by
  cargo) needs nothing on a bare runner, and maps the Cargo version: SemVer's `-` becomes `~`,
  and one tilde is enough -- SemVer already orders `dev` after `beta` as dpkg does, where PEP 440's `.devN` needed
  two. Its tests check the order with `dpkg --compare-versions`, not against a table.
- Release (`.github/workflows/release.yml`, from a `v*` tag): tests and the tag/`Cargo.toml` version check, then
  crates.io by trusted publishing, then the packages -- one runner per architecture (`ubuntu-24.04`,
  `ubuntu-24.04-arm`), since `build.sh` packages the machine it runs on -- then the GitHub Release and the signed apt
  and dnf repositories on this repository's `gh-pages` (`yogsagot.github.io/navigator_rs`). The repository scripts
  (`packaging/linux/repo/`) add to the checked-out site and refuse to publish fewer packages than `EXPECT_AT_LEAST`;
  the apt index is per architecture (`binary-amd64`, `binary-arm64`), not Python's `binary-all`. Secrets and variables
  as Python's: `GPG_PRIVATE_KEY`, `GPG_KEY_ID` (the *signing subkey's* 16-hex-digit long id: nfpm
  rejects a fingerprint as out of range and the stub primary of an `--export-secret-subkeys` export with `no valid
  signing keys`; the published-key check matches it against the keyring's `pub` or `sub` records), plus
  the variable `GPG_SIGNING_FINGERPRINT` (the signing subkey's, where Python's workflow writes its own literally);
  `make-signing-key.sh` makes them. CI's subkey is exported **without a passphrase**, as Python's: nfpm cannot
  decrypt a protected subkey under the `gnu-dummy` primary stub (`signing key is encrypted`, re-measured against
  nfpm 2.49.2), so there is no `GPG_PASSPHRASE` secret -- do not reintroduce one. The Rust release signs with **its own key**, not Python's: Python's public
  keyring files are not copied; the maintainer runs `make-signing-key.sh` (with a different `NAME=`, since Python's
  key holds the default name) and commits the two public files it writes to `packaging/linux/repo/`. The apt half is verified locally like Python's -- real `apt-get` with private
  `Dir::State`/`Dir::Cache` and a `file://` source, using a throwaway `GNUPGHOME` -- and the rpm half only in CI.
- nav's own layout (Python's `navigator/` package after `4f64a7867`): `main.rs` keeps the command line and the
  `Navigator` hooks; `scheme.rs` the sheet (`load_scheme`, `default_scheme` -- parsed once per thread, Python's
  `@cache` -- `theme_names`, `DEFAULT_THEME`); `widgets/` a directory per screen, in groups since `f8962bbc3` (`shell/`,
  `manager/`, `file_ops/`, `tree/`, `viewer/`, `editor/`; `about_dialog/` at the top), and the screen as markup,
  `shell/shell/shell.nml` + `shell/shell/shell.rs`. nav's `build.rs` runs navml-build over `src`
  (Python's `python -m navml build navml navigator`) with two roots: `crate`, and `navml` spelled `::navml`, whose
  `src` navml's build script publishes (`links = "navml"`, `cargo::metadata=src=..`, read as `DEP_NAVML_SRC`), so
  `MkdirDialog(Dialog)` resolves navml's components from a crates.io build as from the workspace. `Shell::screen(tree, left, right, scheme)` is its only
  constructor (the root, so no `insert`); tests and hooks borrow `Shell` and `Manager` from the tree.
  **A property a widget navigates is seeded, never bound**: a markup line is a binding, and `Panel::enter` assigns
  `path` on every descent, so `Manager::on` sets `left.path` and `right.path`, and `Shell::screen` `console.cwd`.
  `load_scheme` registers `Panel::ICONS` and calls `navml::widgets::register_properties()` (Python's `import_all`:
  `cluster::LOOK`, `scroll_bar::CHARS`) itself so no caller has to (tested in a fresh process, re-running the test
  binary on one ignored test, since the registry is process-wide). A `#:` doc in markup lands on the item its line
  becomes, with a blank line above it. The generated module is `#[allow(dead_code)]` at its `include!` in a binary,
  where no one reads the menu bar's or key bar's id. `.deb`/`.rpm` need nothing for it: the markup is compiled in.
- The widget library (Python's `233dc93a9`): Turbo Vision's controls. Rust stand-ins for Python's virtual dispatch:
  **`ActivateEvent`** (navml's `control`), delivered to one widget with `Tree::deliver(id, &event)` (its instance
  handler, else `on_custom_event`), replaces the overridable `activate`/`shortcut_match`: `ActivateEvent::shortcut(c)`
  for a modal's Alt+letter walk (`Modal::activate_shortcut` over `Modal::controls`, stopping at the first that
  `reaches` it), `ActivateEvent::new(c)` for a label's link; `was_answered`. A component lifted out of its node while its
  own method runs cannot receive the `ClickEvent` its button raises, so `Modal`'s Alt+letter walk is an **instance
  `KeyEvent` handler** and `Dialog`'s commands are **instance command handlers**, set in `build` (they take the
  component out only to read it). `Widget::focus_order` reorders
  `Tree::focusable` of a scope (`Dialog` puts its buttons last). `ClusterKind` (mark offset, brackets, chosen/toggle
  fns) is what `CheckBoxes`/`RadioButtons` pass `Cluster`; `ListViewer`'s overridable painters are a `ListPainter`
  trait its embedder implements (`paint(frame, surface, painter)`), its keys a `ListKey` (Declined/Taken/Choose)
  answer, and its rows `Item` (an `Rc<dyn ListItem>` -- `Any + Display` -- equal by identity; `Item::get::<T>`). A
  `Reactive` needs `PartialEq`, hence that and `Answer`'s identity equality. **`Dialog::execute(waker, make)`** is
  Python's `await dialog.execute(app)`: it refuses with `DialogError::AwaitedFromHandler` when
  `navkit::application::is_dispatching()` (a thread-local set around each `handle`; Python's `_dispatching`), builds
  and overlays the dialog through `Waker::call`, awaits a tokio oneshot that `close`/`unmounting` answer, then
  `Tree::discard`s it (remove, dispose effects, drop the node -- `remove` keeps it in the arena). `Answer` is
  `Option<Arc<dyn Any + Send + Sync>>` (`Answer::CANCEL`, `Answer::of`, `get::<T>`); a derived dialog says what OK
  means with `Dialog::set_accept` (Python overrides `accept()`). `Tasks` keeps the `Waker` (`Tree::waker()`). Dialog
  `x`/`y` are bound in `build` (Python's root-block `parent` is refused here). `InputLine::CARET` declares `bar` but the
  application reads `caret` from the sheet, as Python's does. nav: `Panel` embeds `ListViewer` (focus is "active":
  `Panel:focused`, `Manager::mounted` focuses the left one), F7 spawns `make_directory`, and `read_directory` offers no
  `..` for a bare `.` (pathlib's `Path(".").parent == Path(".")`; Rust's is `""`). The golden desktop
  (`navigator/tests/fixtures/desktop-80x24.txt`, Python's file) is painted by an ignored test re-run in a fresh
  process started in a temporary directory, since Python's `chdir` would race the parallel tests. Until
  Python's `47ce0a4bb` "Tab fix" a change of focus alone (Tab, a click on the other panel) did not repaint in Python;
  Rust always repainted after every batch, so that commit only brought the test (`tab_repaints_on_its_own`).
- Movable windows (Python's `8e74819a7` + `a766b5a60`): the old `Window` is **`Modal`** (fixed, centred, `modal`,
  `modal_width`/`modal_height`; x/y bound in `Modal::build`), `Dialog(Modal)`; **`Window`** is a desktop window (markup
  properties title/closable/zoomable/resizable/min_width/min_height/zoomed, nothing about its rectangle bound:
  `Widget::layout` is `Shape::fit`, clamp or fill when zoomed). navkit gained `Tree::raise_child`/`lower_child` (a
  reorder, no unmount), `Widget::render_after` (after the children), mouse capture on the tree (`capture_mouse`,
  `release_mouse`, `mouse_capture`; the application's `dispatch_mouse` calls `Tree::dispatch_captured` first, a release
  ends it, unmounting the holder or a modal push not holding it clears it), `Widget::intercept_mouse_click`/
  `intercept_double_click` (offered by `Tree::dispatch_mouse` before the children, after the hit test: Python's
  `Window.dispatch_mouse` override), `Tree::emit_soon` (Python's `spawn(emit(..))`, emitted by the loop after the
  dispatch, only while running) and, for tests, `Application::handle_now` (Python's `_handle`, behind `testing`).
  `Desktop` (Rust only) owns `active_window` and **the saved focus per window** (Python keeps it on the window, which is
  lifted while the press that activates it runs); `Desktop::with`/`Window::with` lift one to call it. A window's
  `active` state is a `Reactive<bool>` bound to the desktop's `active_window` cell, which `Desktop::open` and
  `Window::mounted` hand it (`Window::desktop`); each window re-fits itself from a mounted effect on its desktop's size
  (Python's desktop runs one `_fit_windows`); `Desktop` keeps the default layout, so a cascade reaches `Window::layout`.
  nav: **`Shell`** (markup, the root: menu, console always showing, desktop with `visible: !parent.console_visible`,
  key bar; `Shell::screen(tree, left, right, scheme)`, `toggle_console(tree, id)`, the generated `on_desktop_emptied`)
  and `Manager(Window)` (`framed = false` set in its build, opens zoomed, `Manager::on(tree, left, right)`; since its keys
  became commands its `on_key` is Window's, as Python's inherited one is, so Ctrl+F5 starts the keyboard move). A press on
  a zoomed title only takes hold (`Drag::Unzoom`): the first move unzooms under the pointer and carries on as a move,
  so a press alone stays half of a double click. `Panel`
  has `title_margin`. `Console::start` takes a `Waker`. The Navigator hooks decline the mouse while a modal is up. Alt+X is the
  application's too (it was `Manager`'s, so closing the file manager took it along), but `Quit { desktop: true }` is
  vetoed while the console is showing over a window (`Navigator::console_over_windows`): then it is the child's Meta+X.
- Clock (Python's `4b537c9a4` + `f8b88db47`): navkit's **`Tree::call_every(period, callback)`** (Python's
  `Application.call_every`; `navkit::timers`) returns a `Repeat` (`cancel`, `is_cancelled`); the registry is the
  tree's (`Tree::repeats()`, a shared `Repeats` handle an effect can hold), since a widget reaches only the tree. A
  repeat registered before the loop is armed when it starts, inside the `LocalSet`: a `spawn_local` task on a tokio
  `interval_at` with `MissedTickBehavior::Skip` (Python's skip rule exactly) that queues `Message::Tick(key)`, which
  the loop runs as a handler (`is_dispatching`, a panic stops the application) unless the repeat was cancelled since.
  Stopping cancels every one. The callback is `for<'a> Fn(&'a mut Tree) -> TickFuture<'a>` (a sync one is refused
  by the type, a `compile_fail` example); a zero period panics where Python raises `ValueError`. `Repeat::fire`
  (behind `testing`) queues a tick, for Python's test calling `_fire`. navml's **`Timer`** is Rust only (Python's
  is Python only): `interval: Reactive<i32>` ms, armed by a mounted effect, stopped in `unmounting`,
  `is_ticking()`, emits `TimerEvent` (`on_timer`). nav's **`Clock`** (markup + Rust, `widgets/shell/clock/`) sits in the
  Shell after the menu bar; its time is `Clock::now: fn() -> (u32, u32)`, `wall_clock` by default (libc
  `localtime_r`: std has no local time, and this is the UI edge), which the golden test pins to `12:34` where Python
  monkeypatches its module's `now`. Python's test at `f8b88db47` still asserts the old 1000 ms interval; ours
  asserts 500. On the pty, the clock's five cells and a hidden cursor's position (the last cell written, often the
  clock's) differ by timing, so a comparison masks both.
- Scrollbar (Python's `84d32c8b4`): `list_viewer.nml` places a `ScrollBar` child (`id: bar`) on the right frame,
  visible only while the list overflows, its value the **cursor** (Turbo Vision's rule); `ListViewer` implements
  the generated `ListViewerEvents::on_bar_scroll`. The bar's lines read `error` and `rows`, which Python keeps on the
  hand-written class; the markup half is built first, so both are **markup properties** here (`error:
  Option<String>`, and `rows` bound in the root block to `(self.height - 2 - self.header).max(0)`), no longer the
  hand-written `Reactive`/`Computed`. `Panel::layout` now delegates to its `ListViewer` (Python's inherited
  size-only component layout): navkit's default layout would have handed the bar the panel's width.
- Layouts (Python's `bbf6e48d4`): navml's `widgets/layout/` is a **group** (a `mod.rs`, no file of its own name;
  the directory tests recurse into it) of Rust-only components -- `layout` (the shared core `Layout`, Python's plain
  one, plus `distribute`, `LinearPlan`, `BASIS`/`GROW`, `hint`), `horizontal_layout`, `vertical_layout`,
  `stack_layout`, `dock_layout` (`DOCK`), `grid_layout`. Python's subclasses override `plan`; here each concrete
  layout hands its embedded `Layout` an `Rc<dyn Plan>` (`fn plan(width, height, children: &[Geometry]) ->
  Vec<Option<Rect>>`), and Python's `LinearLayout` has no struct (`LinearPlan`, and the name in `type_names`).
  Arranging is an effect registered in `mounted`; the children list is not reactive, so navkit gained
  **`Widget::children_changed`** (called by `Tree::add`/`remove`/`raise_child`/`lower_child` on the parent, unless it
  is lifted), Python's `add`/`remove` overrides. **Known difference**: the effect cannot hold the tree, so it assigns
  each child's rectangle directly (bound sides stepped around) where Python calls the child's `layout()`;
  `Widget::layout` and `children_changed` have the tree and do call it. A hint is a child's `style:` block naming
  `basis`/`grow`/`dock`: the build-time check only knows the style properties of the components a document imports,
  read from `const` items with a literal key, so each concrete layout's `impl` spells out the ones its children carry
  (`HorizontalLayout::BASIS` = `StyleProperty::number("basis", 0)`), and `Layout::with_plan`/`DockLayout::build`
  register them at run time before any child's inline style is parsed. The resolver now takes a Rust-only type's
  names from the literals of its `fn type_names` (`ShellMarkup::TYPE_NAMES` is `["Shell", "DockLayout", "Layout",
  "Component"]`), and a markup-only component derived from another (Field) delegates `layout` and
  `children_changed` to its base (Python's MRO puts the base's `layout` first). Rewritten onto layouts:
  `Field(HorizontalLayout)` (the caption's `inline_style` binds `basis`), Dialog's buttons in a centred `row`
  (`button_row` gone), Manager's panels in a `panels` row, and `Shell(DockLayout)` (bars docked, the clock `dock:
  none`, console and desktop both `fill`), whose hand-written half delegates `layout`/`mounted`/`children_changed`
  to its base and keeps its own fill.
- Groups (Python's `ecd4ddc53`): a directory under `widgets/` holding no file of its own name is a **group** of
  components, and its `mod.rs` declares them and re-exports none. navml has two: `layout/` and `dialog/` (the Colors
  dialog's *Dialogs* group -- every control a dialog is made of, beside `Modal`, and `Dialog` itself at
  `dialog/dialog/`); `desktop`, `spacer`, `timer` and `window` stay at the top. `navml::widgets::X` re-exports every
  component wherever it sits. Tests find a shipped file by the component's name at any depth (`component_directory`:
  the directory of that name holding a file of that name, as Python's `rglob`), and the directory tests recurse into a
  group. **`generate_directory` prunes its `out`**: Python's halves are checked in and moved with their markup, while
  `OUT_DIR` outlives a move, so a call removes every `*_nml.rs` under its `out` that starts with
  `generator::MARKER` and that it did not write this time, and the directories that leaves empty; never a foreign
  file, and never inside a nested directory another call marked as its own `out` (`build::OUT_MARKER`,
  `.navml-out`: navml generates its fixtures into `out/tests`).
- `:not()` and hover (Python's `026ab9eac`): a `Compound` carries `negated` (a `:not(..)` before the `::part`, matched
  against the widget) and `part_negated` (after it: classes and states of the part only); `Compound::specificity`
  adds the argument's, as CSS, and `Compound::state_names` includes negated states, so `Stylesheet::state_names`
  (the part cache's key) does. The hand parser refuses what Python's patterns do, in its words: a combinator,
  whitespace or a comma inside, a part inside, a type or name after a part, an empty or a nested `:not`.
  `disabled` moved from navml's `Control` onto every **`Geometry`**, beside three computeds: `inert` (disabled here
  or above -- what `focus`, `focusable`, `focus_path`, the mouse hit test and every control's input ask),
  `focus_within` and `hovered`. All four are built-in states like `:focused` (nav's sheet now says `Button:inert`).
  `focus_within`/`hovered` cannot hold the tree, so every geometry is made with the tree's shared cells
  (`TreeCells`: sheet, glyphs, and the focused and hovered widgets' *geometries*, which `set_focused`/`set_hovered`
  write) and walks `parent` from there, telling itself apart by its `x` handle -- reactive, so a reparenting
  re-answers. **`Tree::hovered`/`set_hovered`** (Python's `Application.hovered`; the tree's, as the focus is),
  cleared when the hovered widget is removed; `Tree::widget_at(id, x, y)` is the hit test as a question. The terminal
  asks for mode 1003 (`MOUSE_ON`); the application turns a plain motion (`Move` with `MouseButton::None`, crossterm's
  `Moved`) into a hover move before `on_event` and offers it to nobody, a press moves the hover too, the modal
  confines it, and a captured mouse leaves it alone. Any reactive write marks the tree dirty, so a hover restyle
  repaints untold.
- Commands (Python's `2fe84d300`): **`navkit::commands`** -- `Command: CustomEvent` (`title()`), a `Binding` is an
  `Rc<dyn Command>` (`binding(Save)`; a unit struct is Python's class binding, `Quit { desktop: true }` its instance),
  `parse_key` (canonical spelling, Python's refusals), `key_table(&dyn Widget)` (merged down `base()`, the derived
  binding winning; a bad table panics at insert, where Python's class creation raises). Rust cannot ask whether a
  widget has `on_<command>`, so a widget **declares** what its `on_custom_event` runs (`Widget::handles() ->
  Vec<EventType>`, unioned down `base()` by `handled_commands`); an instance handler for the type counts too.
  `Widget::enables(id, tree, command)` is the veto, asked **down `base()`, any level vetoing**, since a Rust derived
  widget does not inherit its base's override (MkdirDialog keeps Dialog's "Enter needs a default button"). Each node
  stores its table and handled types at insert. The routing is the tree's: `origin` (the focus path's head inside the
  modal or the root), `chain`, `command_target` (nearest handler decides, its no is final, then the application),
  `command_enabled`, `run_command` (emitted from the origin), `bindings` (outside-in, nearest winning, the
  application's on top unless a modal is up); `dispatch_key` runs each widget's table before its `on_key`, and a
  disabled or unclaimed command leaves the key to go on. **The application's part** is registered on the tree at
  `Application::new` (`ApplicationCommands`) from **associated** `Hooks::keys()`, `handles()` and `enables(tree,
  command)` -- the tree cannot reach the hooks -- and its table runs before `Hooks::on_key`, not under a modal. A
  command the application runs travels the unclaimed queue to `Hooks::on_custom_event` after the dispatch, so
  `run_command` reports it claimed rather than Python's hook answer. navml: `navml::commands` (window and dialog
  set), `Desktop` keys/handles/enables (`WINDOW_KEYS` gone), `Dialog`'s markup `keys:` block. The **`keys:` block**:
  root only, `key: Command` lines (parser: `KeyTable`/`KeyBinding`, canonical keys, Python's refusals); checks refuse
  a widget reference (`self`, `root`, `parent`, an id, an own attribute: "'x' is not imported ..."), and whether the
  value is a command is rustc's, at the cited line; the generator writes `<Name>Markup::keys()` (`Rc::new(..) as
  Binding`, each line cited) and a markup-only component's `Widget::keys`; a hand-written half returns it from its
  own. nav: `crate::commands`, the application's table (Ctrl+O, F1, F10, Alt+X since Menus), Manager's `keys:` block
  (Tab, Alt+R, Ctrl+R, F2..F8; handles SwitchPanel, Rescan, MakeDirectory), and a **`KeyBar`** that reads
  `Tree::bindings` and greys what `command_enabled` refuses (`key`/`label` parts with a `disabled` part state). It paints through
  **`Widget::render_in_tree(id, tree, frame, surface)`** (default: `render`), navkit's new hook for a widget whose look
  depends on the rest of the tree, where Python's `render` reaches `self.application`. Python's `@computed` probe of
  enablement holds the tree here as an `Rc<RefCell<Tree>>`.
- Menus (Python's `0b3841d16`): navml's **`widgets/menu/` group** -- `menu_item` (`MenuNode`, the embedded base of
  every entry: invisible from its constructor, `hidden` reactive, found with `Tree::find::<MenuNode>`; `MenuItem` with
  `text`, `key` and `command: MenuCommand`, an `Option<Binding>` that a markup `command: MakeDirectory` line converts
  into, since **a plain field assignment in generated code is now `= ::std::convert::Into::into(expr)`**),
  `menu_line`, `sub_menu` (`SubMenu`, and Python's `MenuContainer` mixin as free functions over a container id --
  `entries`/`all_entries`/`entry`/`item_for`/`add_item`/`add_submenu`/`add_line`/`add_entry`/`remove_entry`/
  `move_entry`/`clear` -- with an `Anchor` (`Entry`, `Caption`, `Kind` via `Anchor::kind::<C>()`, `Command`) and a
  `Place` (`End`/`Before`/`After`, so Python's "not both" `ValueError` is the type's); a missing anchor is
  `MenuError` in Python's words), `menu_box` (`MenuBox::with(tree, frame, menu, behind)`, `measure`, `enabled`,
  `step`, `key_caption`), `menu_bar` (`MenuBar` and `menu_session::MenuSession`, the modal full-screen layer). The
  bar and its session share a `Copy` **`BarState`** (`bar`, `current`, `session` cells) and the session's logic is
  `Session` methods taking the tree, since each runs while the other or itself is lifted; `BarState::close` removes
  the layer at once and `discard`s it through `Tree::waker()` after the dispatch. Everything entries-dependent
  paints from `render_in_tree`. navkit gained `Widget::render_before_child` (the shadow under each box, so a nested
  box shades its parent), `Tree::place_child`, the `*_from(start)` forms of `origin`/`chain`/`command_target`/
  `command_enabled`/`bindings` (Python's `start=`; the application's table shows when no modal is up or a start is
  given), and `commands::{same_command, key_label, key_for}` (command equality is type plus `Debug` text; `key_for`
  takes the first binding in the table's key order, where Python takes insertion order). The generator delegates
  `render_in_tree`/`render_before_child`/`render_after` of a markup-only derived component to its base. navml's
  `OpenMenu` (cmMenu); the desktop's keys are now Alt+Z (zoom) and Ctrl+F4 (close). nav: markup-only
  **`MainMenu(MenuBar)`** (`widgets/shell/main_menu/`, DOS Navigator's whole menu, ids `system`, `file`, `file_view`, ...;
  Rust strings, `Quit::default()`), the `Shell` handles `OpenMenu` and opens Alt+letter from its `on_key`, F10 is the
  menu (quit is Alt+X, or File > Exit), the commands carry DOS Navigator's status-line titles (`PullDown` gone), the
  `KeyBar` is a `TStatusLine` (`KeyBar::items(tree, width)`, a click runs the item and is always claimed), and the
  old `menubar` widget is gone.
- History (Python's `d65654aaf`): **`navml::history`** (`HistoryStore`: per-id lists, newest first, `limit` unpinned
  entries (`MAX_ENTRIES` 20), pinned ones never evicted; `to_data`/`load_data` over a `Data` map of `Entry`, a bare
  string being `Entry::from`). Python's process-wide `HISTORY` is **`history::shared()`, the thread's
  `Rc<RefCell<HistoryStore>>`**: the application runs on one thread, and each test has its own, so nothing clears it
  between tests as Python's conftest does. navml's Rust-only **`dialog/history/`**: `History` (the `▐↓▌` button,
  `link`/`history_id` reactive, `store`) and `HistoryList` (a modal `ListViewer` embedder, layout a no-op). They act
  while one another is lifted, so they share a cloned **`HistoryHandle`** (button id, both cells, store: `record`,
  `open(tree, value)`, `choose`); `InputLine::history: Option<WidgetId>` is set by the button in `mounted` (Python
  keeps an effect on `link`; a link changed after mounting is not followed) and Down in the line hands the line's
  own text to `open`, the line being lifted. `Dialog::record_history(id, tree)` runs from `on_ok_click`. `Field`
  gained `history_id` and a `History` child (visible when named); `MkdirDialog`'s is `"mkdir"`. The store tests are
  navml's `tests/test_history.rs`, the dialog ones nav's.
- Directory tree (Python's `11171fe48`): navml's Rust-only **`dialog/tree_view/`** -- `TreeNode` (a shared handle,
  equal by identity: name, `with_data` (a constructor's step, before the node is shared), `expanded`, a weak parent,
  children given or read lazily by a `Loader` with an optional `Probe`, an `io::Error` reading as none), `TreeRow`
  (`Display` is the name), `ChosenEvent { node }`, and `TreeView`, a `ListViewer` embedder (`root`, `collapsible`,
  `revision`, `search`, computed `selected_node` and `shift`). Opening, closing, `select` and `locate` are
  **`TreeCells`**, a `Copy` handle of the view's cells, so an effect can steer a view. `ListPainter` gained
  `row_selected` (a tree does not fill the cursor's line), and the list's scroll bar is `rows + header` tall
  (Python's change). navkit gained `Repeats::is_running`. nav: `commands::ToggleTree` (Ctrl+T, Manager > Directory
  tree); Rust-only **`DirectoryTree`** (`widgets/tree/directory_tree/`: `directory_root`, `show_path(cells, path)`,
  `count_files`, `files_line`, the two info rows, `rows` rebound two shorter, `show`/`reload`); the Manager's `DirectoryTree` child is **`id:
  directory_tree`**, since `tree` is the name every generated `build` takes, so Python's `on_tree_chosen` is
  `on_directory_tree_chosen`. `Manager::tree_replaces` steers `active_panel`; `toggle_tree` places the tree before
  the passive panel (`Tree::place_child`); the two follow effects are registered in `mounted`, and the "cursor at
  rest" wait (`NeedLocated`, `Manager::LOCATE_DELAY`, `locate_delay` for a test) is a repeat that cancels itself
  on its first tick, since an effect cannot spawn a task but can hold `Tree::repeats()`. TreeView's tests are
  navml's `tests/test_tree.rs`, the file manager's nav's.
- Change directory dialog (Python's `382783769`): **a Rust-only widget's `Deref` target is its base to markup** --
  `source` reads `type Target = ..` of an `impl Deref for`, and the resolver merges that type's attributes and
  events into the Rust-only one's (its own winning), so a `TreeView:` block may set `ListViewer`'s `framed` and
  `DirectoryTree` inherits `ChosenEvent` (its re-declaration is gone). `ListViewer` gained markup properties
  `framed`, `inset` and `inner_width` (bound in the root block; `rows` and the bar's `y` read `inset`), and
  `TreeView` paints and hit-tests through them. nav: `commands::ChangeDirectory` (Alt+T, Panel > Change
  directory), markup+Rust **`ChangeDirDialog(Dialog)`** (`widgets/tree/change_dir_dialog/`; `insert_at(tree, frame,
  start)`, `buttons_row` of five, OK's answer an `Answer::of(PathBuf)`), whose ids `directory_tree` and `location`
  are Python's `tree` and `where` (a generated `build`'s parameter, a Rust keyword). Its buttons are built after
  the tree and `Dialog`'s own row is hidden, so `Dialog::focus_order` already gives Python's order. MkDir over
  it is a spawned task that reaches the tree back through `Waker::call`; the manager's error dialog is the shared
  `manager::cannot_make_directory`.
- Change directory window (Python's `69b811c2d`): `commands::OpenTreeWindow` (Disk > Directory tree) and markup+Rust
  **`TreeWindow(Window)`** (`widgets/tree/tree_window/`; `insert_at(tree, frame, start)`, a frameless `DirectoryTree`
  child `id: directory_tree` sized one column into the frame, so its bar stands on the frame's right edge; `keys:`
  Escape closes, Ctrl+R/Alt+R `Rescan`, which it handles; `mounted` focuses the tree). Its generated
  `on_directory_tree_chosen` stub declines, so `ChosenEvent` walks up to the **`Shell`**, which handles
  `OpenTreeWindow` (`Shell::open_tree_window`, on the active panel's directory while the manager is mounted) and
  claims a `ChosenEvent` nobody nearer did by sending the manager's active panel there. `DirectoryTree`'s rows and
  info band read `inset`/`inner_width`, and a frameless `ListViewer` fills only its rows' columns. A test emits the
  command with `Tree::emit_soon(tree.origin(), ..)`, where Python spawns `run_command`.
- New Manager menu (Python's `6b15605a6`): `commands::NewManager` (Ctrl+F3 in the application's table, so it works
  from the console with no file manager open; Manager > New). The `Shell` handles it: `Shell::new_manager` opens a
  zoomed `Manager` with both panels on the active one's directory (else the working directory) and, if the console
  is showing, hides it and activates the new window -- inline, since the shell is lifted and `toggle_console`
  takes its id. **`Shell::active_manager(tree)`** (the topmost `Manager` among `Desktop::windows`) replaces
  `shell.manager` for the tree window and the unclaimed `ChosenEvent`; `shell.manager` stays the first one. On the
  pty, Ctrl+F3 with none open lists the process's working directory, which the harness makes differ (Python runs
  in its export).
- Tree view key bindings (Python's `39cdc37c5`): `TreeView`'s Left and Backspace go to the parent node (Backspace
  closing it, through `TreeCells::collapse`), Right is `TreeView::descend` (the first child, else `refresh` and
  down a row) -- no longer Up and Down.
- Dynamic navbar (Python's `9c6c01ca7`): the key bar follows a held Alt, Ctrl or Shift. navkit:
  `events::Modifiers` (Copy, `of(names)`, `names()` in canonical order) and `ModifiersEvent`, an `Event::Modifiers`
  the application turns into **`Tree::modifiers()`** (reactive, the tree's as the hover is) and offers to nobody, not
  even `on_event`. crossterm already decodes the kitty protocol (`CSI u`, releases, repeats, a bare modifier as
  `KeyCode::Modifier`, focus in/out), so Python's parser half is **`terminal::KeyboardState::translate`**, owned by the
  input thread in place of a bare `from_crossterm`: the held set, a release being no key, a bare modifier only moving
  the set (its own bit forced by the press or release), a kitty key correcting a lost release, `FocusLost` emptying
  it. **Legacy input never holds**: Python tells the kitty form by its bytes; crossterm's press looks the same either
  way, so a press counts only once a bare modifier, a repeat or a release has been seen. crossterm folds Shift into a
  shifted character, so an upper-case one holds Shift and a symbol leaves it as it was. `TerminalInfo::kitty_keyboard`
  (`NAVKIT_KEYBOARD` `legacy`/`none`/`off` or `kitty`, else not plain; in `FULL`); `Terminal` pushes
  `KEYBOARD_ON` (`CSI >31u`, focus reports) after bracketed paste and pops it before. **Known difference**: Python's
  SS3 with a modifier (`ESC O 5 R`) is dropped by crossterm's private parser; it matters only on a legacy terminal.
  `commands::KeyTable` is now insertion-ordered (Python's dict) and `Tree::bindings` nearest first, each table in its
  order, the application's last (overriding in place); `commands::layer_key(held, key)`. navml: Size/Move, Next and
  Previous are untitled, Next/Previous are **F9/Shift+F9** (Ctrl+F6 is nav's Calculator). nav: the modifier rows'
  commands (`SortBy` ... `DeleteSingle`, unhandled, so greyed), Manager's `keys:` block in `StatusDef hcFilePanel`'s
  order, Rescan titled `Re-read`, ChangeDirectory untitled, NewManager `New Manager`, Utilities > Calculator bound.
  `KeyBar::items` reads its row from `tree.modifiers()` (function keys, then held letters in bindings order) and shows
  a key without its modifiers. On the pty, pyte prints the final `u` of the kitty pop at the hidden cursor, so an exit
  screen's text differs where that cursor does.
- Modal overlay dimming (Python's `b9e48b6f0`): **`Tree::set_dim_modal`** (opt-in, experimental; the tree's because the
  render walk is, set by `Application::with_dim_modal`, Python's `dim_modal=`): just before the *top* modal paints,
  `Tree::render_tree` restyles every cell painted so far faint through **`Surface::restyle_whole`** (a `View` forwards
  to its target, a `ScreenBuffer` runs `ScreenBuffer::restyle`, once per distinct style; any other surface does
  nothing). Python's `MenuSession` overrides `render_tree` and so never reaches the hook: an open menu dims nothing.
  Rust's walk is the tree's, so that is **`Widget::dims_beneath`** (true; `MenuSession` says false). nav's
  `--dim-modal`/`--no-dim-modal` (argparse's `BooleanOptionalAction`, default on); `Navigator::application` leaves it
  off, as Python's `Navigator(...)` does, so tests paint undimmed. pyte has no faint attribute: the pty driver tracks
  SGR 2 per drawn cell itself (skipping `38;2;r;g;b`'s parameters) and compares a `.faint` grid.
- Dim truecolor (Python's `1eaa5f2b4`): **a `dim` cell is dimmed by colour on a truecolor terminal**, not by SGR 2,
  since VTE draws a direct-RGB foreground at full strength under faint. `TerminalInfo::adapt_style` runs
  `capabilities::dim_colors`: a known background (RGB, or an index from 16 up) scaled by `DIM_BACKGROUND` (0.75), a
  known foreground mixed `DIM_FOREGROUND` (0.35) toward it (or black), each channel rounded half to even as Python's
  `round` is; SGR 2 stays for a foreground only the terminal knows (default, unpinned index below 16) and below
  truecolor. The pty drivers inherit `COLORTERM=truecolor`, so the backdrop compares as colours.
- Window open event shows desktop (Python's `322cebb68`): navml's `Desktop::open` raises **`OpenedEvent`** (declared
  beside `EmptiedEvent`) through `Tree::emit_soon`, so only while the application runs, as Python's
  `spawn(emit(..))`; the `Shell`'s generated `on_desktop_opened` brings the windows back over the console
  (`Shell::hide_console`, `toggle_console`'s hiding half, since the shell is lifted), and `new_manager` no longer
  does it itself, so Disk > Directory tree from the console shows its window too. On the pty a window opened with no
  file manager to follow lists the working directory, which the harness makes differ.
- Windows list (Python's `289337f3d`): Window > List (**Alt+0**, the desktop's key; `navml::commands::WindowManager`
  "List") is DOS Navigator's *Windows Manager*: navml's Rust-only **`WindowList`** (`widgets/window_list/`, a
  `ListViewer` embedder `Deref`ing to it; rows are `WindowRow { window, name, closable }`, names read once per window;
  Enter emits the tree's `ChosenEvent`, its node carrying the window as data) and markup+Rust
  **`WindowManagerDialog(Dialog)`** (`widgets/window_manager/`; `insert_for(tree, frame, desktop)`, `listed`,
  `refresh`, `buttons_row`, `close_selected`; OK answers `Answer::of(WidgetId)`; Close greyed by a mounted effect on
  the row's `closable`). The desktop spawns `window_manager(waker, desktop)`, which first asks through `Waker::call`
  whether any window would be listed (Python builds the dialog and checks; `Dialog::execute` shows what it builds).
  Python's overridable `Window.list_name()` is **`Window::list_name(tree, id)`** -- the title unless
  `Window::set_list_name` gave a closure, as `Dialog::set_accept` stands for `accept` -- and nav's `Manager` names
  itself after the panel the desktop will give back (`Desktop::saved_focus`). **A window with nothing focusable holds
  the keyboard** (`Window::take_keyboard(tree, id, holding)`, its `is_holding_keyboard` cell, which `Desktop::open`
  keeps a copy of, since a press activates a window while it is lifted); its guard is "under the root", not
  `is_mounted`, because a desktop's own `mounted` runs before its windows are flagged. **Known difference**: crossterm
  reads every `CSI n;m R` as a cursor-position report and drops it, so a legacy xterm's modified F3 (`ESC[1;5R`,
  Ctrl+F3) never arrives; the pty drivers send `ESC[13;5~`. Under the kitty protocol F3 is `CSI 13;..~` and works.
- Tile, cascade, close all (Python's `0dc7b57eb`): navml's `TileWindows`/`CascadeWindows`/`CloseAllWindows` (no
  key; Window > Tile, Cascade, Close all), handled by the `Desktop`. `Window` gained the markup property `tileable`
  (on by default, unlike `ofTileable`) and `Window::locate` (raise to the minimum, unzoom, no clamp).
  `Desktop::tileable_windows`, `Desktop::tile`/`cascade` (associated functions over `&Tree`: they only write reactive
  cells, `MostEqualDivisors`/`DividerLoc` as private `most_equal_divisors`/`divider`), and `close_all(&mut self, ..)`
  through `close_window`, since the desktop is the one running. `enables` answers the three from the whole stack.
- About dialog (Python's `8f29de908`): nav's `commands::About` (≡ > About), which the `Shell` handles by spawning
  `Dialog::execute` of markup+Rust **`AboutDialog(Dialog)`** (`widgets/about_dialog/`: `buttons: "ok"`, `prompt:
  about_text(&project_info())`; the hand-written half centres `message` and turns its `links` on). **`crate::about`**
  reads the facts from Cargo's `CARGO_PKG_*` at compile time -- the workspace `[workspace.package]` table and nav's own
  description -- where Python reads `pyproject.toml` in a checkout or `METADATA` once installed; a binary carries
  what it was built from, so there is one route (`split_author` reads Cargo's `Name <address>`, as Python's
  `getaddresses` reads `Author-email`). navkit: **`Style::link`** (`Option<&'static str>`, interned by
  `style::link_to` so a style stays `Copy`; not in `STYLE_FIELDS`, never declared by a sheet, ignored by `sgr`),
  written by `render_diff` as OSC 8 (`screen::hyperlink`, switched only where it changes, closed at the end of a
  frame) when `TerminalInfo::hyperlinks` (`NAVKIT_HYPERLINKS` `on`/`off`, else any interactive terminal but `TERM=linux`;
  `adapt_style` drops a link it may not send). navml's `StaticText` gained `links` (`static_text::urls`, Python's
  `https?://\S+` by hand, and `link_urls` over the cells already drawn). Python's `1da32abfb` and `cba790e83`
  "Screenshot" (`tools/screenshot.py`, writing `docs/screenshot.svg` and a block of the README) are skipped, as docs.
- Command line (Python's `cfe9b5748`): nav's **`crate::subshell`** -- `Subshell`, the user's `$SHELL` on the
  console's pty with an rc that prints private marks (`ESC ] 6973 ; nonce ; A|B|D [; data] BEL`, nonce from
  `/dev/urandom`, rc files in a 0700 temp dir; `shell_argv` for bash/zsh/sh/dash, else bash or `/bin/sh`;
  `shell_quote` is `shlex.quote`). The prompt between A and B is held back and fed only before a sent command; a
  silent ` cd -- dir` is queued when the panel's directory differs; marks are matched by hand, a cut-off one kept
  as a tail. Python's callbacks are a **`Report`** (`fed`, `finished: Option<CommandFinished>`) each step returns,
  and the pty's handlers come in a `Connection` the `Console` builds (they look the console up by id).
  `CommandFinished` is a `CustomEvent` the console raises with `emit_soon`; the `Shell` claims it. zsh turns
  bracketed paste on *after* the prompt's B mark, which Python's next commit answers by always bracketing a line for
  zsh (see Command line shell prompt; the wait this step had is gone). `Console` owns `subshell: RefCell<Subshell>` (its `process` an `Rc` shared with the size effect) and its
  `busy` cell; `start(id, tree)`, `run(id, tree, command, cwd)` (a quiet console, or a start that fails, answers
  `CommandFinished` 127 at once), keys go to the program only while busy, the caret only while busy; `ran` records
  what `run` would have run (Python's tests replace `console.run`). navml's `InputLine` gained `build_accepting` and
  public `replace_selection`/`move_to`. nav's Rust-only **`CommandLine`** (`widgets/shell/command_line/`, embeds
  `InputLine`, not focusable, `prompt` part, history `"command"` on Ctrl+E/Ctrl+X, Escape clears): **its prompt is
  asked when it paints** (`render_in_tree` calls a `PromptSource` the `Shell` sets, `Shell::command_prompt`), since a
  binding cannot find the active panel; the scroll and the caret it painted are kept for the questions asked
  without a tree, the caret in an `Rc<Cell>` the `Shell` shares. The `Shell` docks it after the key bar, types what
  reaches its `on_key` on it, answers `cursor_position` for it, and handles `ExecuteCommandLine`/`CommandLineHome`/
  `CommandLineEnd` (the application's Enter/Home/End, disabled while the line is blank, Execute also while busy),
  `run_command`, `command_finished`; Ctrl+O's flip is a free `toggle` over the cells, since the shell is lifted.
  navkit: **`Application::cursor` walks the focus path**, the first caret winning. `ConsoleScreen::display` (pyte's
  `display`). `Navigator`: Alt+X is vetoed only while a program runs; a paste goes to the program, else onto the
  line (`split_lines` is `str.splitlines`). The sheet's three `CommandLine` rules are literal colours, as Python's.
  `test_subshell.py` is `subshell.rs`'s tests, on a bare application (tokio is a dev-dependency for its timeout).
- Terminal palette (Python's `50025800e`): **a child program's cells are never pinned** -- navkit's
  `Style::terminal_palette` (per cell like `link`, not in `STYLE_FIELDS`, ignored by `sgr`), set by
  `console::style_of`; `TerminalInfo::adapt_style` then resolves its colours with `adapt_with(color, false)`
  (Python's `adapt(color, pinned=False)`; `adapt` is `adapt_with(color, true)`), so `ls --color` in the console
  paints the user's theme whatever `--palette` says.
- Terminal input (Python's `a3f50726b`): **while a program runs it gets every key, Ctrl+O included** --
  `Shell::program_has_keys` (busy and the console focused), which `Shell::enables` and `Navigator::enables` both
  ask first, disables every command, so the key falls through to the console. navkit's `terminal::encode_key_with(event,
  application_cursor)` (Python's keyword; `encode_key` is the `false` case) sends DECCKM's `SS3` arrows and xterm's
  modifier parameter on special keys (`CSI 1;5A`, `CSI 15;5~`, Shift+Tab `CSI Z`); `encode_mouse(event, tracking,
  sgr)` encodes modes 9/1000/1002/1003, SGR 1006 or legacy. `ConsoleScreen` reads the program's modes
  (`application_cursor`, `mouse_tracking`, `mouse_sgr`, `alternate`) off vt100. **Most of Python's `_Screen` has no
  counterpart**: vt100 already keeps an alternate grid without scrollback, and dispatches CSI on its intermediates,
  so a private or `>` form it does not know draws nothing (Python's tests for both are kept and pass); the
  "parser rebuilt after pyte raises" test has nothing to port. What is left is **answers to queries** (`CSI 5n`,
  `CSI 6n`, `CSI c`, pyte's three), a `vt100::Callbacks` that keeps them for `ConsoleScreen::take_answers` --
  where Python calls a `respond` callback, so the screen stays `Send` -- and the `Subshell` writes them down the pty
  after each feed (the console's seed discards its own). The `Console` sends keys in the program's cursor mode,
  passes the mouse on while `tracks_mouse` (busy and a mode on; `typed` records both), and Navigator's wheel
  scrolling steps aside for it. Python's parser test `a_left_press_still_parses_as_left` is crossterm's.
- Command line shell prompt (Python's `e3f2da2f1`): **the command line shows the user's own prompt**, colours and
  all; `<dir>>` (`Shell::command_prompt`) stands in for `sh` and until the shell has printed one in the directory in
  front. The bash and zsh hooks *bracket* whatever `PS1` the rc or a prompt command left (`__nav_wrapped`). A B mark
  puts the held-back prompt and the shell's directory in **`Report::prompt`** (Python's `on_prompt` callback);
  `Report::merge` joins a step's reports. `Console::prompted` decodes it with **`prompt_cells`** (a
  `PROMPT_COLUMNS`x1 `ConsoleScreen`, cut at the cursor, so a multi-line prompt leaves its last line) into the
  reactive `prompt`/`prompt_cwd`. `CommandLine`'s `PromptSource` now answers `(String, Vec<Cell>)`; it paints the
  cells when there are any (`shown_cells` cuts from the left, a halved wide character becoming a space;
  `prompt_width` is what room, clicks and the caret count; `over` fills what the shell left uncoloured from the
  line's style), and `Shell::command_prompt_cells` is empty while `prompt_cwd` differs from `front_directory`.
  **`Subshell::sync(cwd)`** sends the idle shell a silent `cd` (now, or at its next prompt; `wanted` is asked once).
  Python's `_follow_panel` is an effect; finding the panel in front takes the tree, so the `Shell`'s prompt source
  calls `Shell::follow_panel` each time the line paints, a captured `followed` cell keeping it to once per move.
  `Console::synced` records instead (Python's tests replace `Subshell.sync`). **`LINE_EDITOR_WAIT` is gone**:
  Python now brackets every line for zsh (`is_zle`), which closes the race the wait had worked around. navkit:
  `AppContext::is_tty`, so `Navigator::on_start` starts the shell at once on a real terminal. The subshell tests run
  in a `HOME` of their own (`Subshell::environment`, set or removed variables on top of Navigator's; `shell_argv`
  takes the user's `ZDOTDIR`), where Python monkeypatches the process's.
- Terminal fixes (Python's `4a401df79`): **the clipboard**. navkit's `clipboard` (`wl-copy`/`wl-paste` under
  Wayland, else `xclip`/`xsel` under X, two seconds at most; `which`, `copy_command`/`paste_command` and their
  `_with` forms over an environment) and `base64` (std has none; `decode` is lenient, as Python's
  `b64decode(validate=False)`). `TerminalInfo::clipboard` (`NAVKIT_CLIPBOARD`, else any interactive terminal but
  `TERM=linux`; in `FULL`) gates OSC 52 (`terminal::clipboard_osc`, `clipboard_query`; `TerminalDevice::set_clipboard`/
  `query_clipboard`, which `FakeTerminal` records). **A widget reaches only the tree**, so `Tree::copy_to_clipboard`/
  `request_clipboard` queue a `ClipboardRequest` the application carries out after each dispatch
  (`Application::copy_to_clipboard`: OSC 52, and on a tty the tool on a thread; `request_clipboard`: the tool on a
  thread, else the OSC 52 query; what comes back is an `Event::Paste`). `Hooks::on_paste` returns whether it took the
  paste; if not, `Tree::dispatch_paste` walks the focus path to `Widget::on_paste`. **crossterm decodes no OSC**: an
  OSC 52 reply arrives as Alt+], characters, then Ctrl+G or Alt+`\`, so `KeyboardState::translate` holds an Alt+]
  while the next characters spell `52;`, gathers the rest into a paste, and releases what it held as keys on a
  mismatch, or after `CLIPBOARD_HEAD_WAIT` (50 ms, Python's) when the input thread finds nothing more to read.
  `tools/keyprobe.py` is navkit's `examples/keyprobe.rs`; it prints crossterm's event and the translation, **not the
  raw bytes**, which crossterm reads itself. navml's `InputLine`: a drag selects (captured, copied as the primary
  selection on release), a double click selects a word, a middle press pastes the primary one, Ctrl+Ins copies (the
  selection, else everything), Ctrl+C copies only a selection, Shift+Del cuts, Shift+Ins/Ctrl+V paste, and a paste's
  lines are joined by spaces (`split_lines`, now navml's, is `str.splitlines`); `pointer`/`select_word` take the
  column the text starts at (`TEXT_ORIGIN`, or `CommandLine::text_origin`, the prompt less its own scroll).
  `ConsoleScreen::text(start, end)` and `console::ordered`. nav: the rc hooks gained `__nav_complete`,
  `__nav_history`, `__nav_atuin` and the C/H/O/R/U marks; the `Subshell` queues each line with a `Mode` (`Command`,
  `Silent`, or `Reveal`, hidden until the O mark, whose D mark finishes nothing), and answers `complete`, `history`
  and `search_history` (atuin, from the U mark's `up_binding`/`search_binding`) in the order asked, as
  `Report::completions`/`histories`/`chosen`, which the `Console` raises as `CompletionsReady`, `HistoryReady` and
  `HistoryChosen` (`emit_soon`) for the `Shell` to claim. **Python's tests replace `Subshell.complete`, `history`
  and `search_history`; the `Console` has `completer`, `history_entries` and `searches` for that**, and its
  `complete`/`history` answer an `Asked` (`Refused`, `Pending`, `Answered` by a test at once). The console selects
  with the mouse unless a running program tracks it (reversed, cleared by output and scrolling; Ctrl+Ins, or Ctrl+C
  while idle, copies; a double click takes a word; Escape clears). `commands::CompleteCommandLine` is Tab in the
  application's table, enabled as Enter is plus `Console::can_complete`. The `Shell`: one candidate completes (`/` for
  a directory, else a space, shell specials backslashed), agreeing ones extend, others open nav's Rust-only
  **`CompletionList`** (`widgets/shell/completion_list/`, embeds `HistoryList` -- whose `button` is now an `Option`, with
  `build`, `selected` and a public `close` -- and dims nothing). Python hands the list two callables; **here it
  raises `CompletionChosen` and `CompletionTyped` up to the `Shell`**, which refills and moves the lifted list
  through its `items`/`cursor` cells and `Geometry`. Up/Down on the idle, focused console walk the shell's history
  (the command line's own if it cannot be asked), Up and Ctrl+R run atuin where the user's do. Known: Python's
  4096-byte limit on a mark cut across reads is inherited, so a `C` mark longer than that, split, is lost.
- Active panel cwd fix (Python's `39440ecd0`): `Manager::active_panel` answers the panel that **last** held the
  keyboard while neither does (the console after Ctrl+O, a dialog), not the left one; a private `last_panel` cell,
  kept by an effect registered in `Manager::mounted`. `Shell::command_directory` is public, for the test.
- Enter to run executable (Python's `e08390f06`): Enter (or a double click) on a file the user may execute
  (`libc::access(X_OK)`, Python's `os.access`) raises nav's **`ExecuteFile { path }`** (`widgets/manager/panel/`, in
  `Panel::emits`) up to the `Shell`, which runs `./name` (escaped) unless a program is running; any other file is
  left alone. `commands::InsertName` (Ctrl+Enter, Alt+Enter) and `InsertPath` (Ctrl+Shift+Enter, Alt+Shift+Enter)
  in Manager's `keys:` block, handled by the `Shell` and enabled while the active panel has an entry: the name, the
  whole path, or on `..` the directory itself ending in `/`, typed by `CommandLine::insert_name` (a space after
  unless it ends in `/`, one before after a word: `CMDLINE.PAS`'s `Separators`). A Ctrl+double click on a row is
  Ctrl+Enter, Shift making it the path. **The panel is out of the tree while its own key or click raises these**, so
  the `Manager` keeps both panels' `path` and `selected` cells (`Manager::active_path`, `active_entry`) and the
  `Shell` asks it, where Python reads the panel. `Panel::reload` keeps the cursor on its entry (or where it was if it
  went) and the scroll, for a re-read of the same directory only. navml's `ListViewer` chooses on a bare Enter
  only. `keyprobe` also quits on Ctrl+C and counts `q` on the decoded keys. Python's `test_subshell.py` change
  (clearing the prompt event before asking) has no counterpart: the Rust helper already takes an answer and a
  prompt arriving in one read. On the pty, Ctrl+Enter is sent as a kitty terminal sends it, with the modifier's
  press and the releases: a bare `CSI 13;5u` holds Ctrl in Python and not in Rust (legacy input never holds).
- View window (Python's `71a8cdd81`): **F3 is DOS Navigator's internal viewer** (`FVIEWER.PAS`). nav's
  **`crate::viewer`** is the model (`ViewSource`: `FileExt::read_at` into cached chunks, never mapped, so a truncated
  log cannot `SIGBUS`; byte offsets as `i64`, nothing counts lines; `&self` methods over cells, since a widget paints
  from `&self`). UTF-8, and an undecodable byte or a control is its CP437 glyph (`cp437`, Python's codec as a table);
  a zero-width character is dropped unless it is a C1 control (Python asks `unicodedata`, which no allowed crate
  has). **The search is matched by hand** (`SearchPattern`: per character the sorted encodings of its case variants
  -- `CASEFOLD` holds the 21 single-character folds `lower` misses -- and an optional word boundary at each end;
  UTF-8 is prefix-free, so nothing backtracks; `find_iter` is non-overlapping, as `re.finditer`). It runs on a
  `std::thread` through a `Send` **`Finder`** (path, size, or the bytes of a file that reported none), and
  **`SearchJob`** is two atomics. Python's module `last_search` is the thread's (`last_search`/`set_last_search`),
  as `history::shared` is. Rust-only **`FileViewer`** (`widgets/viewer/file_viewer/`: `ViewMode`, reactive
  `path`/`size`/`mode`/`wrap`/`filter`/`top`/`x_delta`/`cursor`/`hit`, computed `info_text`; `Clone`, every field a
  handle, so the quick view's effect steers it; `open`, `show(source)`, `close_file`, `seek`, `scroll_rows`,
  `cycle_mode`, `toggle_wrap`, `show_hit`, `key(name)`); markup+Rust **`FileWindow(Window)`** (`insert_for(tree,
  frame, path, mode) -> io::Result`, which opens the file before building anything; `keys:` Esc closes, F3
  `CloseViewer` uncaptioned, F2/F4/F5/F6/F7, Ctrl+F7, Shift+F7, Ctrl+L; `enables` greys Goto in text, Unwrap
  outside it, the repeats with no last search). **A scroll bar's value is an `i32`**, so `bar_units`/`bar_offset`
  count a file past 2 GiB in larger units. Goto and the searches are spawned tasks reaching the viewer through
  `Waker::call`; a search waits `PROGRESS_DELAY` with `tokio::time::timeout` (tokio is now a normal dependency of
  nav), then `tokio::select!`s the work against markup+Rust **`SearchProgress(Dialog)`**, which **reads the job on
  a repeat it registers in `mounted`** (a repeat holds tree handles that cannot cross to the task, where Python's
  watcher owns it); Stop answers a cancel. Markup+Rust **`GotoDialog`** (`parse_address`: hex, `$` or `0x`) and
  **`ViewerFindDialog`** (`insert_with(tree, frame, last)`; the caption's link to the field's line is set by the
  hand-written half, since markup cannot reach a child's child). **Ctrl+Q** is markup+Rust **`QuickViewer`** (a
  framed `FileViewer`; the bar's `visible` is bound in `build` to the viewer's focus, which is no markup property;
  `show_in(viewer, path)`). The `Manager`'s `tree_replaces` became `replaced`/`replacement` (reactive) and a
  computed `tree_replaces`; **`Manager::switch_view`** is DN's `SwitchView`, shared by Ctrl+T and Ctrl+Q, Tab
  moves between a panel and the replacement (`focus_target`), and the quick view follows the active panel through
  an effect over the kept panel cells. F3, File > View > As Text / As Hex (`ViewAsText`, `ViewAsHex`) spawn
  `view_file` on the window's desktop, or *Cannot view file*. `palconv` gained Python's **`DEPARTURES`** (`default`
  [117] is `#d8d8d8`, marked in the theme's comment; [85] and [76], the panel's and the editor's *Normal text*, too
  since `f4570ef00`); every theme still matches Python's byte for byte. Tests:
  `navigator/src/tests/viewer.rs` (Python's `test_viewer.py`, a child of `tests.rs` to share its helpers);
  Python's monkeypatched slow `_find` is `viewer::slow_searches`, a thread-local hook a `Finder` takes when made.
  Read-only, as Python's is.
- Edit window (Python's `b8188b33b`): **F4 is DOS Navigator's editor** (`MICROED.PAS`). nav's **`crate::editor`** is
  the model, a module per Python one: `document` (`Document`: lines and **each line's own `Ending`**, so a file
  round-trips byte for byte; `newline` the ending used most, the first seen winning a tie; `load` refuses a non-regular
  file as the viewer does), `columns` (`glyph`, `advance`, `width`, `column_of`, `index_at`, `cells`; the cursor lives in
  columns and may stand past a line's end), `buffer` (`EditBuffer`: grouped undo, typing merged by `Merge`, modified as
  a **save point**, no redo) and `save` (`write_file`: a temporary beside the file renamed over it, mode and owner kept,
  a symlink followed; written in place for a hard-linked file or an unwritable directory). **A line is a
  `Vec<Code>`**: Python keeps an undecodable byte as a lone surrogate (`surrogateescape`), which a Rust `char` cannot
  be, so `Code` holds Python's numbers -- a code point, or `U+DC00 + byte` from `Code::escaped` -- and
  `decode`/`encode_into` are the exact pair. `glyph` cannot ask `unicodedata`: a C1 control is `·`, as in the
  viewer, and any other character `char_width` gives no columns is not drawn. Rust-only **`FileEditor`**
  (`widgets/editor/file_editor/`; `Clone`, every field a handle -- the buffer an `Rc<RefCell<EditBuffer>>`, `revision`
  standing for the text -- so methods take `&self`; `open(path, new)`, `save`, `type_text`, `insert_text`,
  `go_column`, `follow`, `seal`; computed `modified`, `line_count`, `info_text`; the `:overwrite` state; its own key
  table of the editor commands, handled in `on_custom_event`; the size follow is an effect registered in `mounted`,
  where Python's `layout` calls it). The movements are `commands::MoveLeft { extend }` and so on (a `movements!`
  macro: Python's `EditorMovement` base has no Rust counterpart, `::EXTEND` is the Shift binding). Markup+Rust
  **`EditWindow(Window)`** (`insert_for(tree, frame, path, new) -> io::Result`, which discards the window when the
  file will not open; `FileSaved { path }`, raised from the window with `emit_soon` and claimed by the `Shell`, which
  re-reads every panel on that directory; `save(waker, editor)` and the close question are tasks). **Asking before
  closing**: navml's `Window::set_close_question(must_ask, ask)` is Python's overridden `must_ask`/`ask_to_close`, as
  `set_list_name` is `list_name` -- `must_ask` a closure asked on the loop, `ask` an `AskToClose`, an `Arc` closure
  `Send` so a task can fetch it, starting a future on the loop's thread; `Window::must_ask`, `close_question`,
  `request_close` (the close icon, which answers for itself while lifted), `spawn_close_asking`, `ask_to_close`,
  `close_asking`. The `Desktop`'s Ctrl+F4 and `close_all` (`close_all_asking`, stopping at the first no), the window
  manager's Close and `Navigator`'s Quit (`quit_asking`) ask. navml's `Dialog` gained **`yes-no-cancel`** (OK
  captioned *Yes* by a binding, a `no` button answering `Answer::of(false)`; `buttons_row` is four). navkit gained
  **`Widget::edits_text`** (read down `base()` at insert, `Tree::edits_text(id)`, so it answers while lifted), which
  `Shell::editor_has_keys` walks the focus path for: the command line's Enter, Home, End, Tab, InsertName and
  InsertPath step aside, and a paste goes to the editor; and **`Waker::ask`**, a `call` whose answer comes back to
  the awaiting task (None if the loop never ran it). Taken early, from Python's later commits, since Python broke at
  this one: `SearchProgress` unbinds the OK caption before renaming it *Stop* (`7de74e08e`; at `b8188b33b` Python's
  Search Progress raised and its long-search test hangs), and the key-bar test counts Edit as enabled (`f43ce4387`
  "Tests fix"; Python's fails at `b8188b33b`). Tests: `navigator/src/tests/editor.rs` (Python's `test_editor.py`).
- Shell prompt flashing fix (Python's `83d2a5a7f`): `Subshell::sync`'s silent `cd` is queued as `Mode::Follow`, and
  the shell is **`catching_up()`** (running, with a sync wanted or that `cd` not yet answered by its prompt). While
  it is, `Shell::command_prompt_cells` keeps the last prompt instead of `<dir>>` flashing up for a frame; a `cd` that
  fails still falls back to `<dir>>`, since `Console::prompts` (bumped at every prompt) makes the next one re-decide.
  `Console::pretend_catching_up` stands in for Python's monkeypatched property. On the pty the flash shows only in
  the raw stream (`tree/alpha>` written twice without the fix, never with it, nor by Python).
- Button redesign (Python's `7de74e08e`): **the button is DOS Navigator's `TButton`** -- a plain face, `►`/`◄`
  (`▶`/`◀` since `306c06e5a`, full-size where CP437's `►◄` draw squat; `>`/`<` below `GLYPHS_UNICODE`, `button::MARKERS`) on the one Enter would press, and a half-block shadow (`▄`,
  `█` down the column, `▀` under; whole cells in the shadow's colour in ASCII); the brackets are gone. navml's
  `Button` gained the markup property `down` (the caption's `x` follows it), `am_default` (a bound `Reactive`
  registered as the `:am_default` state: `default`, unless another `Button` in the same nearest-modal group holds
  the keyboard) and computed `marked`. It reads the focus through navkit's new **`Geometry::tree_focus()`** (the
  tree's focused geometry, a shared cell like `focus_within`'s), since a binding cannot hold the tree. **A click
  comes on the release**: a left press on the face puts it down and captures the mouse; while held it is down
  over the face or the column it moves into, and only a release there clicks. Python asks whether the application's
  capture is the button; the blur effect cannot ask the tree, so the button keeps `is_mouse_held`. Enter and the
  Alt shortcut press at once. Space holds the button down until its **`KeyReleaseEvent`** where the key promised
  one (**`KeyEvent::releases`**, not compared by `==`), else flashes for `FLASH` (0.1 s, a `Tree::call_every` that
  ends itself); a held Space pops up without a click when the focus leaves. navkit: `Event::KeyRelease`,
  `KeyboardState::translate` turning a kitty release into one and a kitty press into a key with `releases`,
  **`Tree::dispatch_key_release`** (the focused widget alone -- no key table, no walk up -- and only inside the
  modal; an instance handler first) and `Widget::on_key_release`. As before, a kitty press counts as one only once
  a bare modifier, a repeat or a release has been seen, so a lone `CSI 32u` flashes in Rust where Python waits for
  its release. The sheet's `Button:default` rules became `:am_default`, and the caption repeats the button's four
  rules (`Button StaticText`, ...). The pty driver's `dialog` mode presses, drags off and back onto, and releases
  off a button, and sends a legacy and a kitty Space (after a bare Shift, for the reason above).
- Shadows (Python's `5cf49aa12`): **Turbo Vision's drop shadow is navkit's** -- `Widget::has_shadow()` (Python's
  `shadow` class attribute; read down `base()` at insert as `edits_text` is, kept on the node, `Tree::has_shadow`;
  `Tree::set_shadow(id, ..)` is Python's per-instance assignment), painted by `Tree::render_tree` into the *parent's*
  surface just before the widget and after a modal's dim, so the parent clips it, a later sibling covers it and a
  dialog's own is at full strength: `style::SHADOW` (dark grey on black, moved from navml's menu session, which
  re-exports it) over the characters two columns down the right and one row along the bottom from two in. On for
  `Window` (so `Manager`, clipped away while zoomed), `Modal` (so every `Dialog`), `MenuBox` and `HistoryList` (so
  nav's `CompletionList`, which embeds it, as Python's subclass inherits it). `MenuSession`'s
  `render_before_child` shadow is gone; navkit keeps the hook. The modal's dim now restyles through the parent's
  surface, which a view forwards to the whole screen as before.
- Panel display mode (Python's `d5a6dcc0b`): **Ctrl+Y is DN's `cmToggleShowMode`**, per panel:
  `Panel::view_mode: Reactive<ShowMode>` (`Simple`/`Detailed`/`List`; Python's `view_mode` strings, the enum named
  for the command since the file viewer's `ViewMode` is another thing), `cycle_view_mode` (the heading row, `header`,
  comes and goes with it), handled by the `Manager` on the active panel. *Detailed*: Name taking the rest │ Size │
  Attr (`DirEntry::display_attributes`, `stat.filemode` less the type letter, by hand) │ Date (`display_date`, the
  modification time as `DD-MM-YY hh:mm` through libc `localtime_r`); Attr and then Date are dropped while the name
  would be under `MIN_NAME_WIDTH` (`detail_columns`, a free function and a computed). *List*: names alone in columns,
  each as wide as its longest name (characters, as Python's `len`) capped at half the panel (`list_columns`), Left
  and Right moving a column, the scroll a whole column at a time. `DirEntry` gained `mode` and `mtime` (`Default`
  for the rest; a dangling link describes the link itself). Both modes title their columns in the new `heading`
  part (*Column title* `[165]`) with single `│` rules in the list's `divider` (*List divider* `[86]`). navml's
  `ListViewer` grew Python's hooks the Rust way: the markup property **`capacity`** (bound to `rows`, read by the
  bar's `visible` and `page`; the panel rebinds it), **`ListPainter::index_at`** and **`render_items`** (default
  `ListViewer::render_rows`), `take_press_with`/`take_double_click_with`/`take_key_paging` taking them, and the
  follow effect split out (`declare_clamp`, `declare_follow`, `follow_rows`) so an embedder declares its own in
  place of Python's overridden `_follow_cursor`. palconv's `LIVE` gained 86 and 165, but the themes were not
  regenerated (Python's were not either), so they still match Python's byte for byte. The pty driver's
  `showmode`/`showmany` modes (`FIXTURE=fixture_many`, forty files) cover both modes.
- File type marker and select/unselect (Python's `a24e29f58`): **every panel mode keeps a gutter** left of the name --
  the Nerd tier's two-cell icon, else one cell of Midnight Commander's type mark (`DirEntry::type_mark`: `/ * @ ~ ! =
  - + |`, off the mode bits and the new `DirEntry::is_link`, read from the directory entry's own file type).
  **Insert tags** (nav's `ToggleMark` in Manager's `keys:` block): the name joins `Panel::marked` (a `Reactive<Marked>`,
  a `BTreeSet<String>` for Python's `frozenset`; never `..`), the cursor steps down, the gutter shows `Panel::TAG_CHAR`
  `√` (`+` in ASCII) and the row takes the `marked` class (*Selected text* `[87]` / *Selected cursor* `[89]`); the
  footer reads `N bytes in M selected files`. The rescan peeks the tags: kept, less the names that went, on a re-read
  of the directory it last listed (`listed`), dropped on a move. **Space** is `ToggleMarkBySpace`, handled and gated by
  the `Shell` (line empty, and the active manager's `enables(ToggleMark)`). **Gray `+`/`-`/`*`**: `SelectGroup`,
  `UnselectGroup` (`invert`) and `InvertSelection` (`directories`), each with `by_key` (a `group_commands!` macro);
  the instances live in `Manager::gray_keys`, merged into its `keys()` after the markup's, since a `keys:` line names
  a type and cannot construct one with fields -- `plus`, `-`, `*` (MC's rule) and `kp_plus`, `kp_minus`,
  `kp_multiply`, Shift/Ctrl for the variants. `Manager::enables` disables a `by_key` one while the screen's command
  line holds anything (`command_line_has_text` walks up to the `Shell`), so the key falls through and types, and
  every tagging command while the tree or the quick view has the focus within. The menu's entries are the
  `::default()` instances. Gray `+`/`-` spawn `manager::select_group`, which `Dialog::execute`s markup+Rust
  **`SelectDialog(Dialog)`** (`widgets/manager/select_dialog/`: `property select`, the title bound to it, `insert_with(tree,
  frame, select, invert)`; the mask opens on `history::shared()`'s newest `"select"` or `*.*`, selected; OK answers
  `Answer::of((String, bool))`); `Panel::select_group(mask, select, invert)` matches `;`-separated patterns case
  folded with a hand-written **`fnmatch`** (`*`, `?`, `[seq]`, `[!seq]`, ranges; `x.*` also matching a dotless name),
  selecting passes directories over. navkit: `KeyEvent::name` spells a bare `" "` `space` and `"+"` `plus`
  (`KEY_NAMES`; `key` unchanged), `key_label` gained `plus` and the `Gray "+"` captions, and `key_event` names a
  `KEYPAD`-marked `+ - * /` (crossterm's mark on a kitty keypad code) `kp_plus`/`kp_minus`/`kp_multiply`/`kp_divide`,
  `char` kept. **Known difference**: `TerminalInfo::keypad`, `KEYPAD_ON`/`KEYPAD_OFF` (DECKPAM) are ported and
  written by `Terminal` when set, but **detection never sets it**: crossterm drops an `SS3` it does not know -- the
  keypad's operators and its Enter in application mode -- without an event, so Python's `SS3` keypad table and its
  tests have no counterpart, and keyprobe does not push the mode. A legacy terminal's Gray `+` is a plain `+`, which
  the `plus` binding takes. Python's `tags_survive` test passes without its rule (alpha holds no `one.txt`); ours puts
  one there. On the pty a lone kitty `CSI 57412;2u` holds Shift in Python and not in Rust (legacy input never holds),
  so the driver frames it with a bare Shift press and release.
- Glyphs for special file types (Python's `f4318a008`): nav's `icons::BY_TYPE` (Font Awesome and Octicons only,
  keyed by `DirEntry::type_mark`, read with `icons::by_type`) and **`icons::icon_for(name, is_dir, mark)`** -- a
  type in the table beats the directory and the extension (`..` still first). Rust has no default argument, so a
  caller without a mark passes `' '` (Python's default). `xml`/`nml` moved to `nf-fa-code` U+F121, out of the
  `nf-mdi` range Nerd Fonts 3 dropped, which a test now refuses for every glyph (`every_icon`). On the pty, with
  `NAVKIT_GLYPHS=nerd` on a fixture of every type, both sides draw the same codepoints.
- Show/hide hidden files (Python's `ba928bd14`): **Ctrl+H** is nav's `ToggleHidden` ("Hidden"; Manager's `keys:`
  block, Panel > Show/hide hidden files, *Directory Branch* giving up its caption), per panel: `Panel::show_hidden`
  (`Reactive<bool>`, true), `read_directory(path, show_hidden)` and `Panel::toggle_hidden` (a `keep` re-read, so the
  cursor stays and a hidden tag goes with the rescan's intersection). navkit: **`Widget::checks(id, tree, command)
  -> Option<bool>`** (asked down `base()`), `Tree::command_checked`/`command_checked_from` (the target's answer;
  `None` when disabled or lifted), `Hooks::checks` through `ApplicationCommands::checks`; navml's `MenuBox::checked`
  ticks an entry at column 2 (`CHECK` `√`, `CHECK_ASCII` `+`). The `Manager` checks `ToggleHidden` against the
  active panel. **0x08 is Ctrl+H where Backspace is 0x7F**: `TerminalDevice::erase` (termios `VERASE`, read by
  `Terminal::start` before raw mode; `FakeState::erase`), `Application::ctrl_h` set from it at start and handed to
  the input thread's `KeyboardState::ctrl_h`; unknown, 0x08 stays Backspace. On the kitty path (a bare modifier seen)
  crossterm's Ctrl+H is always Ctrl+H, since Backspace is `CSI 127u` there -- where Python tells them apart by bytes.
  **A directory node's data is a `Directory { path, hidden }`** (Python's `node.data` plus `node.show_hidden`), read
  with `directory_tree::path_of`/`directory_of` -- markup included (`ChangeDirDialog`'s `location` line) --
  handed down by the loader; `directory_node(path, name, hidden)`, `directory_root(hidden)`. `show_path` grafts a
  dot-directory it passes through (that one only). `DirectoryTree::set_show_hidden` re-reads on a change through a
  `Clone` **`HiddenSwitch`** (`hidden_switch()`), which the manager's follow effect holds to keep the Ctrl+T tree on
  the active panel's setting; `ChangeDirDialog::insert_at` and `TreeWindow::insert_at` take `hidden`, which the
  manager and `Shell::open_tree_window` pass. icons: `HIDDEN_FILE` U+F016 and `HIDDEN_FOLDER` U+F114 for a
  dot-name with nothing more specific. The pty driver's `hidden` mode sends a raw 0x08 (a pty's erase is 0x7F).
- Backspace to go up (Python's `89f9a3479`): nav's **`GoParent { by_key }`** (untitled; a plain struct, since
  `group_commands!` adds a second field) in `Manager::gray_keys` -- `backspace` with `by_key` (disabled while the
  command line holds text, so the key edits it: DN's `fmoBackGoesBack`), `shift+backspace` and `ctrl+pageup`
  without -- refused like the tagging commands while the tree or quick view has the focus within (so the Ctrl+T
  tree keeps its own Backspace). `Panel::go_up` is choosing `..` from anywhere, nothing at `/`. navml's
  `ListViewer` no longer takes Ctrl+PgUp as PgUp. The pty driver frames its kitty Shift+Backspace with a bare
  Shift, as before.
- File type color grading (Python's `200d7778d`): nav's **`crate::filetypes`** -- `BY_TYPE` (MC's type mark ->
  class: `executable`, `symlink`, `stale-link`, `device`, `special`), `CATEGORIES` (DN's `archive` and the custom
  groups `image`, `media`, `document`, `source`, `temp`, as masks), `category_of(name, is_dir, mark)` (the type
  winning, a plain directory and `..` none, a plain `*.ext` looked up in an index built once, the odd patterns
  after every extension; Python's `lru_cache` has no counterpart), and the mask matcher moved out of the panel
  (`patterns`, `matches`, the hand-written `fnmatch`). `Panel`'s `row_style` adds the class; `navigator.nss` gives
  each a rule between `.directory` and `:selected`. palconv gained Python's **`DERIVED`** (a variable with no DN
  slot, written as an alias of a slot's: `$image-fg: $highlight-custom-1-fg;`) and **`DERIVED_DEPARTURES`**
  (`default`'s symlink, temp, source, image, document, device, special), and `LIVE` marks 173-181; every theme was
  regenerated and matches Python's byte for byte, as do the sheet and the golden desktop (the `.txt` rows are
  documents now).
- Quick search (Python's `55395eaad`): **Ctrl+S is Midnight Commander's quick search** (nav's `QuickSearch`
  "Search" in Manager's `keys:` block, refused like tagging while the tree or quick view has the focus within):
  `Panel::quick_search` (`Reactive<Option<String>>`), `start_quick_search`, and `search_key` ahead of the list's
  keys in `Panel::on_key` -- a typed character moves the cursor to the first name from it that begins so (case
  folded, `*`/`?` wildcards by hand in `begins_with`, where Python compiles a regex; `..` never found) or is
  refused, Backspace drops one, Ctrl+S finds the next, wrapping; Enter and Esc end it, any other key ends it and is
  declined. A press, a change of directory (the rescan) and losing the keyboard (an effect in `mounted`) end it
  too. The footer reads `Panel::SEARCH_LABEL` and the text, and `Widget::cursor_position` puts the caret after it
  (navml's `ListViewer::label_x(width, text)`, the footer's centring). **Python's `edits_text` became a property
  here**: navkit gained the opt-in **`Widget::edits_text_now() -> Option<Computed<bool>>`**, read down `base()` at
  insert and kept on the node beside the fixed answer, so `Tree::edits_text` follows the panel's `searching` cell
  while it is lifted, and the command line's Enter, Home, End and Tab step aside during a search.
- List view last column (Python's `4f6613d5d`): `Panel`'s list-mode heading draws a divider only between columns,
  none after the last, even when room is left after it (`divider_glyph` is `pub(crate)` for the test).
- File name scrolling (Python's `dca65875f`): a name too long for its column ends in `...` (`panel::fit_text`,
  measured in cells; `ELLIPSIS`, `text_width`, `skip_cells` -- half a wide character a blank -- and `window_text`,
  whose first cells become the marker once scrolled, so the window does not move), in every mode; the list mode's
  last column ends its names at the frame so the marker shows. In the simple and detailed modes **Left/Right are
  nav's `ScrollNames { step }`** (untitled, in `Manager::gray_keys` after GoParent's; the list mode's panel takes
  them first and moves a column): `Panel::name_scroll` (reset by a change of directory or mode), the computeds
  `max_name_scroll` (the longest name less the name's room, none in the list mode) and `name_offset` (the scroll
  clamped to it), `can_scroll_names`, `scroll_names`. `Manager::enables` refuses it while the tree or quick view
  has the focus within, while the command line has text, and when there is nothing to scroll that way, so the key
  moves the caret.
- Borders meeting the frame joins (Python's `6e26e63de`): a column divider meets the panel's frame in the tee
  `Geometry::box_joins` matches to it (`┬┴` single, `╤╧` double, `+` in ASCII) at each end, wherever the frame's
  horizontal still stands on that cell -- the title and the footer keep theirs (`Panel::render_header`, framed
  only; `column_spans` is `pub(crate)` for the tests).
- Copy/Move (Python's `4df253f19`): **F5 and F6 are DN's `FILECOPY.PAS`**. nav's **`crate::filecopy`** is the model
  (`CopyRequest`, the copy modes `OVERWRITE`..`REFRESH` and option bits `CHECK_FREE`/`PRESERVE`/`FOLLOW_LINKS`/`MOVE`,
  `resolve_target` with DN's wildcard masks, `run(request, job, here)` answering what it copied in full); a
  `CopyJob` is an `Arc` of atomics and a question slot the worker puts a `Question` in (`Overwrite`, `NoRoom`,
  `Failure`, `CreateDirectory`) and waits on with `recv_timeout(POLL)`, which the loop takes (`take_question`) and
  answers with a `Reply`; `pause`/`resume`/`stop`. Python's monkeypatched `os.rename`, `_free_space`, `CHUNK` and
  `open` are the thread-local `filecopy::hooks` (tests only); `umask()` is read once, on the loop's thread. Known
  difference: extended attributes are not copied (no allowed crate, and std has none). Markup+Rust **`CopyDialog(Dialog)`**
  (`widgets/file_ops/copy_dialog/`; `insert_for(tree, frame, entries, here, other, hidden, is_move)`, `prompt_for`,
  `target_for`, `accept`, `buttons_row`; Python's `move` and button `tree` are `is_move` and `tree_button`; the mode
  and options a thread-local session, as `history::shared`; F10 is nav's `ChooseTarget`, which the Tree button
  shares, opening `ChangeDirDialog` from a spawned task), **`CopyProgress(Dialog)`** (free `fit`/`count` for its
  rows; it reads the job on a repeat it registers in `mounted`, as `SearchProgress` does) and **`OverwriteQuery(Dialog)`**
  (`insert_for(tree, frame, question)`, `stamp`, `describe`; *Rename* asks in a retitled `MkdirDialog`). The
  `Manager` gained `passive_panel` (computed), `selection(tree, panel)` (DN's `GetSelection`), and runs F5/F6 as
  `manager::copy_files`: the dialog, the worker on a `std::thread` with a oneshot for its result, and `watch_copy`,
  a `tokio::select!` over the result, the progress box closing (*Stop* asks *Abort operation?* with the worker
  paused) and a `PROGRESS_TICK`, showing the box after `PROGRESS_DELAY`; a guard stops the worker if the task is
  dropped. Done names are untagged and both panels re-read. navml: `control::caption_runs` (every `~..~` run is
  highlighted, `~~` a literal tilde, the first run the shortcut) and `escape_caption`, which `StaticText::draw_caption`
  honours, so a prompt naming a file escapes it; a `Cluster` taller in items than rows lays them in columns (`item_at`,
  Left/Right step a column; `RadioButtons` choose on all four arrows); the Rust-only **`ProgressBar`**
  (`widgets/progress_bar/`: `value`, `total`, computed `fraction`/`percent`, `done` part, `chars` sharing navkit's new
  `glyphs::gauge` set with the scroll bar), which `SearchProgress` now uses for its gauge (`gauge_text`, `percent`
  and `GAUGE` gone). The sheet's `ProgressBar` rule is *Label normal*, and the golden desktop's key bar shows Copy and Ren enabled.
- Create symlink dialog (Python's `899146cc1`): **Shift+F5 is *Create symlink*** (nav's `MakeLink` "SymLnk", File >
  Create symlink...), a departure: DN had no links, and the key was Split/combine's (`SplitCombine`, gone). nav's
  **`crate::filelink`** is the model (`LinkRequest`, `link_path`, `make_link`, refusing any existing `dest`, a dangling
  link included); Python's `os.path.abspath`/`relpath` are **`filelink::absolute`/`relative_path`**, by hand over path
  components (std has neither; no link is followed). The target is read by `filecopy::resolve_target`, and
  `filecopy::error_message(path, error)` is public (Python's `error_message(error)` reads the name off the `OSError`;
  a Rust error carries no path, so the caller passes it). Markup+Rust **`LinkDialog(Dialog)`** (`widgets/file_ops/link_dialog/`:
  Copy's dialog cut down, `insert_for(tree, frame, entries, here, other, hidden)`, `prompt_for`, `RELATIVE`, one
  session-remembered box, history `"link"`, button `tree_button`). Python's shared `choose_target_line(dialog, ..)` is
  `copy_dialog::choose_target_line(tree, target, here, hidden)`, taking the target `Field`'s id, which either dialog
  has; it now expands `~` as Python's does (`filecopy::expand_user`, public). The `Manager` enables `MakeLink` as it
  does Copy, spawns `manager::make_links` (Copy's facts in a `CopyFiles`, `is_move` unread), which makes the links on
  the loop with no worker, offering a missing directory, and shares Copy's *Skip* box (`ask_skip`, split out of the
  `Failure` answer).
- Symlink display target (Python's `36cf754ba`): `DirEntry::link_target` (`Option<String>`, what `read_link` gives,
  read with the directory so painting costs no system call, shown lossily if not UTF-8), and the footer names a link
  `name -> target` as `ls -l` does, a dangling one included.
- F8/Del remove file(s) (Python's `d0f10bf2c`): **F8 and Del are DN's `ERASER.PAS`**. nav's shared **`crate::job`**
  (Python's `job.py`): `Job<Q, R>` -- stop, pause, resume, `wait_while_paused`, one question slot the worker
  `ask`s and waits on (`POLL`), `take_question` and `PendingQuestion::answer` on the loop, `with_asker` for tests --
  which `CopyJob` now `Deref`s to beside its progress. **`crate::fileerase`** is the model (`EraseRequest { sources,
  recursive }`, `EraseQuestion::{NotEmpty, ReadOnly, Failure}`, `EraseReply::{Stop, No, Yes, All}`, `EraseJob`,
  `run`): every entry counted first for the gauge, a non-empty directory asked about unless recursive, a file the
  user may not write (`access(W_OK)`) asked about, All silencing both, a link never followed; Python's
  monkeypatched `os.unlink` and `run` are the thread-local `fileerase::hooks` (`AFTER_UNLINK`, `RUN`, read by
  `fileerase::runner()` on the loop). nav's `Delete { by_key }` (F8, Del) and `DeleteSingle { by_key }` (Shift+F8,
  Shift+Del, the cursor's entry, never `..`; `Manager::cursor_entry`) are structs as `GoParent` is; the Del pair
  sits in `Manager::gray_keys` and steps aside while the command line has text. Markup+Rust **`DeleteDialog`**
  (*Yes*/*No* relabelled OK/Cancel, *Recursive delete* remembered per thread, focus on Yes; `cut` keeps a name's
  ends), **`DeleteProgress`** (*Erase*, reading the job on a repeat as `CopyProgress` does) and **`EraseQuery`**
  (*Confirm*, `kind` `not-empty`/`read-only` ordering the buttons through `slot`; Cancel/Esc stop). The manager's
  copy watcher became **`watch_job(waker, work, job, make_box, answer)`**, generic over the job's question and
  reply (the answer an async closure), shared by `copy_files` and `delete_files`, which both end in `forget_done` (untag what went in full, re-read
  both panels); `StopOnDrop` holds any `Job`.
  `copy_progress::fit_path` is `fit`'s cut without the box's margin. The golden desktop is Python's again (F8 no
  longer grey).
- Navigator widgets grouped (Python's `f8962bbc3`): **nav's `widgets/` is grouped by purpose, as navml's is** --
  `shell/` (`shell`, `clock`, `command_line`, `completion_list`, `console`, `keybar`, `main_menu`), `manager/`
  (`manager`, `panel`, `select_dialog`), `file_ops/` (the copy, move, link, mkdir and erase dialogs, progress boxes
  and queries), `tree/` (`change_dir_dialog`, `directory_tree`, `tree_window`), `viewer/` (`file_viewer`,
  `file_window`, `goto_dialog`, `quick_viewer`, `search_progress`, `viewer_find_dialog`) and `editor/`
  (`edit_window`, `file_editor`); `about_dialog/` belongs to none. A group's `mod.rs` is a doc comment and its
  `pub mod` lines, re-exporting nothing (the `shell` and `manager` groups allow `module_inception` for their
  namesake member); `crate::widgets::{Manager, Panel, Shell}` stay the way in, as Python's `_WIDGETS` keeps
  `from navigator.widgets import Panel`. Every path gained its group (`crate::widgets::manager::panel::Panel`,
  `OUT_DIR/widgets/manager/panel/...`); `generate_directory` prunes the halves the old paths left. Nothing else
  changed: the resolver needed no rule for a group named like its member, nor for one named `tree`.
- Divider color style (Python's `9ca8e54dd`): a departure -- the detailed and list modes' column rules are drawn in
  the frame's own colours (`Panel::divider` on `$panel-fg`/`$panel-bg`), so a rule and its tees read as one line;
  DN's *List divider* `[86]` is left inert, and palconv's `LIVE` drops 86. Every theme was regenerated and matches
  Python's byte for byte, as does the sheet. Python adds no test; `a_divider_is_drawn_in_the_frame_s_colours` holds
  the rule.
- View/Edit loosing panel focus fix (Python's `9a7b3afd5`): `EditWindow`, `FileWindow` and `TreeWindow` no longer
  focus their editor, viewer or tree from `mounted`, which ran inside `Desktop::open`'s `add` before `activate` saved
  which panel the file manager had, so closing them handed the keyboard to the left panel. Python overrides
  `Window.take_keyboard()`; here **`Window::set_take_keyboard(closure)`** (as `set_list_name` is `list_name()`), set
  in each window's `build`, which the desktop asks through `Window::take_keyboard_with` on activation (and `end_move`
  does), keeping a copy (`Window::keyboard_taker`) from `open` as it keeps `is_holding_keyboard`, since a window may be
  lifted while it is activated.
- Root title color (Python's `8ad0852ed`): while nav runs as root (`shell::running_as_root`, libc `geteuid`; a test
  pretends through the thread-local `shell::hooks::EFFECTIVE_UID`, where Python monkeypatches `os.geteuid`) the
  `Shell` carries the class `.root`, and the sheet's last rule turns every `Window` and `Modal` title, the focused
  panel's and the quick view's while it holds the keyboard white on dark red (`$root-title`). palconv's `DERIVED`
  entries are now a `Derived` -- `Slot(index)`, an alias as before, or `Colors(fg, bg)`, a DOS pair written as
  colours where no slot fits (`root-title`, 15 on 4). Every theme was regenerated and matches Python's byte for
  byte, as does the sheet.
- Tree quick search (Python's `2f995ea6b`): **every tree has Ctrl+S quick search, and it is a path** (DN's
  `SearchForMask`). `QuickSearch` is now navml's command (nav re-exports it), and the matching rule is
  **`navml::quick_search::begins_with`** (case folded, `*`/`?`), which `Panel::find` uses too. `TreeView` binds
  Ctrl+S in its own key table and handles it; `search` is a `Reactive<Option<String>>` (None while off),
  `search_scope`, `search_trail` (`SearchStep { scope, typed, node }`), the computed `search_path`, and
  `type_to_search` (a field the markup reaches through `DirectoryTree`'s `Deref`; Manager's tree sets it false, so
  typing there goes to the command line). `/` opens the match and confines the search to its children (first: from
  the root), Backspace past a `/` climbs back out, Esc ends it, any other key ends it and does its job -- Enter
  chooses. Its `edits_text_now` follows the search; two effects in `mounted` end it when the keyboard leaves or the
  root changes, and a press ends it. A framed tree's footer shows ` Search: path `; `caret_on_name` (a plain field)
  is turned off by `TreeWindow`, which paints the label on its bottom frame in the title's colours and places the
  caret, reading copies of the two cells taken in `build`. `ChangeDirDialog` grows with the screen (three quarters by
  four fifths, 49 by 17 the floor): its controls are bound against the dialog's edges in markup, and
  `modal_width`/`modal_height` are bound in its `build` from the parent geometry, since a Rust document cannot read
  its root's parent.
- Menu entries (Python's `cf24e44e7`): Panel > View mode (`ToggleShowMode`, Ctrl-Y) and Panel > Quick search
  (`QuickSearch`, Ctrl-S) are new entries, and Manager > Quick view gained its command (`QuickView`). The bar closes
  before a command runs, so a search started from the menu keeps the keys typed after it. One test beyond Python's:
  Manager > Quick view opens the quick view.
- File attributes modal (Python's `bed1d6cee`): **Alt+E is DN's `cmSetFAttr` read for Linux** (nav's
  `ChangeAttributes` "Attr", Manager's `keys:` block after Alt+T, File > File Attributes, enabled as Copy is; the key
  bar's Alt row now ends at *E Attr  Z Zoom*). nav's **`crate::fileattr`** is the model: `BITS` (the grid's order),
  `to_items`/`from_items`, `octal`/`symbolic` with `?` for a mixed bit, `parse_octal`, `survey` (`Survey`: common
  bits, mixed bits, a lone uid/gid/mtime, the lone entry's `Metadata` and link target), owners through libc
  (`users`/`groups` walk `getpwent`/`getgrent` under one process-wide lock -- **parallel tests read each other's
  half-written records without it**, which Python's GIL hides -- the rest the `_r` forms; `can_chown_user`,
  `assignable_groups`, `parse_user`/`parse_group`), `date_text`/`time_text`/`parse_mtime` (libc `localtime_r`/
  `mktime`, blank or unchanged is *leave it*), `AttrRequest` (`Recurse` for Python's strings, `RECURSE` the radio
  order), `AttrJob` (`Deref`s to `Job<Failure, bool>`), `apply_one(path, request, follow)` (chown, then chmod when
  changed or a chown cleared set-ID bits, then `utimensat` with `UTIME_OMIT` for the access time) and `run` (DN's
  measure first; recursion touches files, directories or both; a link under a recursion is never followed; a
  directory that cannot be entered is changed first). Python's monkeypatched `assignable_groups`, `os.chown`,
  `os.chmod` are `fileattr::hooks`. Markup+Rust **`AttrDialog(Dialog)`** (`widgets/file_ops/attr_dialog/`;
  `insert_for(tree, frame, entries, here)`, `name_for`, `info_for`, `with_current`): what the effects, the grid's
  keys and OK share is an `AttrState` of cell handles (touched bits, the grid as last seen, the built request),
  since effects cannot hold the tree; the grid/octal effects are registered in `mounted`; `Dialog::set_valid` and
  `set_accept` carry `valid` (an error box spawned through `Tree::waker()`) and `accept` (`Answer::CANCEL` when
  nothing changes). The grid's R/W/X and the `rwxr-xr-x` click are instance handlers, the grid's calling its own
  `on_key` for any other key. **`Modal` puts an Alt+letter `KeyEvent` handler on its node, which shadows a derived
  dialog's `on_key`**, so Up/Down between the lines is a handler set over it that calls `Modal::shortcut_key`
  itself. The octal line's `base: 8` is **`radix: 8`**: `base` is a name the generated code takes. The `Manager`
  spawns `manager::change_attributes` over Delete's `DeleteFiles`: the worker on a thread through `watch_job`, the
  *Erase* box retitled *Attributes* (`DeleteProgress::insert_for` now takes any `JobProgress`, which `EraseJob` and
  `AttrJob` both are), a failure put as the eraser's *Skip*, `forget_done` after. navml gained the pickers:
  **`navml::datetime`** (std has no dates and no allowed crate has them: `Date`, `TimeOfDay`, `format`/`parse` over
  the directives Python's `strftime`/`strptime` use -- `%Y` unpadded and four digits read, `%y` pivoting at 68 --
  and a thread-local `set_clock` for tests; libc `localtime_r` for `today`/`now`, so navml now depends on libc);
  `Cluster`'s optional **`TriState`** (`mixed`/`tristate` cells, `toggle` cycling ? -> on -> off -> ?, `mark_states`,
  Home/End; `CheckBoxes` sets it, `MIXED_MARK` `?`; `RadioButtons`' Home/End choose); `Dialog::set_valid`
  (`Valid(cmOK)`); `History` gained `choices` and an optional **`Picker`** (`open` and `step` closures, Python's
  overridden `open`/`step`/`record`; `choose` dispatches on the line's type), `HistoryList` a `chooser` closure,
  `type_to_search` and a `search` with its footer (`insert_choosing`, `search_for`); `InputLine::drop_history`
  (Down claimed only when something drops). Rust-only **`MaskedLine`** (`mask_for(format)`, digits only, `radix`,
  Up/Down/PgUp/PgDn stepping a run as a number unless a picker steps it), **`ChoiceLine`** (any key drops the list,
  typing searches it, no paste, no caret), **`DateButton`** with its modal **`Calendar`** (24x10, month/year lists
  through `HistoryList::insert_choosing`), **`TimeButton`** with **`TimePicker`**; markup-only `MaskedField`,
  `ChoiceField`, `DateField`, `TimeField`, and `Field` gained `alias choices`. The sheet greys an inert control
  whole and colours `Calendar`/`TimePicker` as the history list (Python's two blocks, the sheet byte for byte).
  Python's `test_pickers.py` is navml's `tests/test_pickers.rs` (the clock pinned with `set_clock`);
  `test_fileattr.py` and `test_attr_dialog.py` are `navigator/src/tests/fileattr.rs` and `attr_dialog.rs`, each with
  one test beyond Python's (clearing a bit under a recursion stays off a link's target; a box pressed back to `[?]`
  is left alone), which mutations showed Python's leave uncaught; `test_history.py`'s addition is nav's
  `a_history_list_does_not_search`. On the pty the fixture keeps its times (`cp -a`), since the dialog shows them.
- Esc-Esc handling (Python's `1213dfd7d`): **a doubled Esc is one Escape key**, so a double tap does not close a
  drop-down and then its dialog. Python's parser joins a second `ESC` that arrives while the first waits out
  `ESCAPE_TIMEOUT`. crossterm already reads `ESC ESC` in one read as one Esc, so what is left is the pair split
  across reads: `KeyboardState::translate_at(event, now)` (`translate` passes `Instant::now()`) drops a plain legacy
  Esc within navkit's new `terminal::ESCAPE_TIMEOUT` (50 ms) of one just reported, never under the kitty protocol.
  **Known differences**, since crossterm decides a lone `ESC` by waiting input rather than a timeout: three in one
  read are one key here and two in Python, and `ESC ESC [ A` is Esc, `[`, `A` (crossterm reports the pair before
  the `[`) where Python reads Esc, Up. The pty driver's steps may now be a list of chunks written 15 ms apart (a
  sequence split across reads); its `escesc` mode doubles Esc on the Alt+E group list whole, split and apart.
- Secondary modals close on a click outside (Python's `4dea889bc`): navkit's **`ClickOutsideEvent`** (a newtype
  deref'ing to the press, as `DoubleClickEvent` is; `on_click_outside`): a left, middle or right *press* that misses
  the top modal -- never a wheel, a move, a release or a double click -- is handed to that modal with
  `Tree::deliver`, in its own coordinates, and navkit dismisses nothing itself. navml's Rust-only **`DropDown`**
  (`widgets/dialog/drop_down/`; Python's mixin): modal, a shadow, `close_on_outside_click` (on), and
  `drop_down::close` (moved from `history`, which re-exports it); `DropDown::build` puts the handler on the node.
  `Calendar` and `TimePicker` embed it as their `base()`; `HistoryList`, whose base is its `ListViewer`, holds one
  beside it (`drop_down`), since `base()` is one chain. `Dialog` gained the markup property
  `close_on_outside_click` (off) and an instance handler that runs `Cancel` from the focus, as Esc does; nav's
  `MkdirDialog` and `ChangeDirDialog` say yes in their markup, and `CompletionList` turns its drop-down's off (it is
  over the command line, not a dialog). Tests beyond Python's: the time face closes too, and a click past the
  completion list leaves it open.
- File attributes modal asks before closing (Python's `d76efd25b`): navml's `Dialog` gained **`yes-no`** (`mfYesButton
  + mfNoButton`: Yes and No, no Cancel; Esc still answers `None`), which the manager's `ask_yes_no` (now
  `pub(crate)`) asks with, and **`Dialog::set_close_question(must_ask, ask)`** -- Python's overridden `must_ask`/
  `ask_to_close`, the same shape as `Window::set_close_question` (`MustAsk`, `AskToClose`) -- behind
  **`Dialog::request_close`**: Esc (the `Cancel` instance handler), the close icon and so a click outside close at
  once unless `must_ask`, else a spawned task asks and closes on yes if the dialog is still up. The Cancel button
  closes without asking, as before. Python's `Modal.request_close` has no counterpart: a plain `Modal`'s icon still
  closes it, and `Dialog` overrides the press itself. `AttrDialog` snapshots every value the user can change when
  built (`AttrState::snapshot`, `must_ask` comparing against it) and asks *Changes will be lost. Are you sure?*
  under *Warning*. Tests beyond Python's: a `[?]` pressed round to blank while the octal line holds the keyboard is
  a change (only the grid's `[?]` can tell then; a mutation showed it uncaught); `copy_dialog::question_of` reads
  a question's prompt and visible captions for the copy and delete tests.
- Owner column (Python's `9284310a1`): `DirEntry` gained `uid`/`gid` (`Option<u32>`, read with the directory) and
  `display_owner` (`user:group` through `fileattr::user_name`/`group_name`, a number where no name is known, blank
  unread), the names cached per id in a thread-local map (Python's `lru_cache`). The detailed mode's `Column::Owner`
  sits between Attr and Date; `Column::width` is now an `Option` (the owner's `None`), measured off the listing by
  `owner_width(items)` -- the longest owner, at least the heading, at most `MAX_OWNER_WIDTH` (17) -- and passed to
  `detail_columns(inset, inner, owner)`, whose computed now reads the items; `DROP_ORDER` gives up the owner first.
  Every detail cell is cut with `fit_text`, so a long owner ends in `...`. Tests beyond Python's (mutations showed
  them uncaught): the owner goes before the attributes at 48 columns, the column is never narrower than its
  heading, the group is looked up as a group, and a long owner's ellipsis on screen. The pty driver takes
  `DRIVE_WIDTH` (80 by default): only a 130-column screen gives a panel room for the column.
- Atuin history fix (Python's `283778cac`): the subshell's environment drops `LINE_EDITOR_VARIABLES` (`READLINE_*`,
  `COMP_*`, which bash exports from a `bind -x` binding -- atuin's search running `nav` with `enter_accept` -- and
  which make bash-preexec take every command for a keybinding), whether inherited or set on top in
  `Subshell::environment`. The bash rc gained `__nav_forget` (drops the line just run if it began with a space,
  since bash-preexec strips `ignorespace`; first in the prompt command and in `__nav_history`, handing
  `__nav_status` on as its status) and keeps bash-preexec's `__bp_install_string` the *last* prompt command. The
  generated bash rc is byte for byte Python's but for `dae43e3f3`'s `bind -X` line taken early. Tests beyond
  Python's (mutations showed them uncaught): the fake installer appends, so it must run once and last, and a
  prompt command reading `$?` sees the command's status, not the clean-up's.
- View menu (Python's `e296ef149`): **a window can put menus of its own on the main bar** while it is active.
  navml's `MenuBar` gained `context: Reactive<Option<WidgetId>>` and `SubMenu` `before`/`after` (a caption,
  tildes and case ignored; neither is the end). **`BarState::entries`** is the shown list -- the bar's own with
  every visible `SubMenu` child of the context spliced in -- and everything that shows, hit-tests or opens the bar
  reads it (`BarState::item_span`/`entry_at`/`hotkey`, which the session uses since the bar is lifted while it
  runs; `MenuBar::entries` for a bar id); `all_entries` and the `add_*` family stay the bar's own. A bad anchor or
  both anchors is a mistake in whoever wrote the window: `try_entries` answers a `MenuError` in Python's words,
  `entries` panics with it, where Python raises at the first paint. `sub_menu::find` is public. nav: the
  `Shell` binds `menu.context` to `if parent.console_visible { None } else { desktop.active_window }`;
  `FileWindow`'s markup has a `view_menu` child (*View*, after *File*: Text/Hex/Dump, Wrap lines, the three
  filters, the searches, Go to address, Store/Save as/XLat greyed with their keys, Close), nav's
  `SetViewMode(ViewMode)` and `SetViewFilter(u8)` (tuple structs, so a `command:` line reads as Python's call),
  `FileViewer::set_mode` (a `ViewMode` has no wrong value) and `set_filter` (panics past `FILTER_TAGS`, Python's
  `ValueError`), and `FileWindow::checks` ticks the mode, the filter and wrapping. Tests beyond Python's
  (mutations showed them uncaught): Enter on a highlighted contributed menu drops it, ASCII is not ticked while
  no filter is, and choosing Text from hex is not F4's next mode.
- Edit menu (Python's `4fd742965`): markup only -- `EditWindow` gained an `edit_menu` child, *Editor* after *File*
  (DN's `dlgEditorMenu` as seven submenus: File, Edit, Search, Paragraph, Block, Misc with its three case
  submenus, Options), contributed to the bar as the viewer's *View* is. Only Save (`SaveText`), Exit
  (`CloseWindow`) and Undo name a command; the rest show DN's keys, greyed. The pty driver's `editmenu` mode
  needs two separate Escs to leave a submenu and then the bar: `ESC ESC` in one write is one key since Esc-Esc.
- Panel menu (Python's `d37179909`): markup only -- *Panel* left `main_menu.nml` (its `panel` id is gone) for the
  `Manager`'s markup (`panel_menu`, after *Utilities*), so it is on the bar only while a file manager is active;
  *Directory tree* (`y`), *Info* (`n`) and *Quick view* (`k`) moved from *Manager* into it, a departure from DN.
  Tests that walk the bar read `MenuBar::entries` (the shell's `menu_entry` helper included), since the bar's own
  children no longer hold *Panel*; the quick-view-from-the-menu test is Panel > `k`.
- Commands split (Python's `3dfd39298`): **a command lives with the group that handles it**. nav's
  `crate::commands` keeps only the application's own (`Help`, `Quit`, `ToggleConsole`) and the `commands!`
  macro (`pub(crate) use`, its impls spelled `::navkit::..` so a group needs no imports for it); each group of
  `widgets/` has a `commands.rs` -- `shell` (the command line's, About, NewManager, OpenTreeWindow,
  ToggleMarkBySpace), `manager` (the panel keys, handled or not, with `group_commands!` and the `by_key`
  structs), `viewer` (with `SetViewMode`/`SetViewFilter`), `editor` (with `movements!`), `file_ops`
  (`ChooseTarget`) -- and a command nothing handles yet goes where its key table binds it. navml likewise:
  `navml::commands` keeps the window set `Desktop` runs, `navml::widgets::dialog::commands` holds `Cancel`,
  `Default`, `SelectNext`, `SelectPrevious` and `QuickSearch` (nav's re-export is gone; nav names it there), and
  `navml::widgets::menu::commands` holds `OpenMenu`. A group's `mod.rs` declares `pub mod commands;` beside its
  components. Python's reason (a component's `__init__` imports its widget) does not bind Rust; the layout is
  kept for the port's shape. The bullets above name commands by their old paths.
- Failed tests fix (Python's `52e3ac20f`): the owner column is as wide as the longest owner, so the user running
  the suite decided whether it fitted (CI's `runner:docker` does not at 60 columns). The detailed-mode test pins
  every owner to `user:group` through the thread-local `panel::hooks::OWNER` (tests' `owner(..)` guard), where
  Python monkeypatches `DirEntry.display_owner`; the divider test accepts the footer's text on the bottom edge as
  it accepts the title's on the top.
- Show/hide a side (Python's `d14232d52`): **Ctrl+F1/Ctrl+F2 are DN's `cmHideLeft`/`cmHideRight`, Ctrl+P its
  `cmSwitchOther`** (nav's `HideLeft`, `HideRight`, `HideInactive`, untitled, in `widgets/manager/commands.rs`;
  Manager > Show/hide left/right/inactive panel). Ctrl+F1/Ctrl+F2 are in the **application's** table (the console
  takes them too), Ctrl+P in Manager's `keys:` block. `Manager::hidden_side: Reactive<Option<Side>>` (`Side` beside
  the manager), `side_view` (the panel, or the tree or quick view in its place), `toggle_side` (the hidden side
  shown; the only side left hidden emits `ToggleConsole` above the lifted manager, as DN's `cmShowOutput`; else
  hidden), `toggle_inactive_side` (never the console), `show_only`, `hide_side` (the window takes the kept side's
  rectangle, unzoomed, so the console shows where the hidden side stood; the kept view takes the keyboard if the
  hidden one had it) and `show_side` (untouched since, the old rectangle or zoom back; moved or resized, it grows by
  the share the hidden side had -- leftwards for the left side, its right edge staying -- then clamped). What a hide
  set aside is a private `Collapse` in a `Cell`. SwitchPanel is disabled while a side is hidden; `switch_view`
  shows a hidden side first. The `Shell` handles HideLeft/HideRight only while the console is showing and a manager
  is open (`Shell::show_manager_side`: `show_only`, the console hidden inline, the manager activated). navml's
  `Window` gained `bounds()` (public) and `refit()`. Tests beyond Python's (mutations showed them uncaught): Tab is
  refused, not only going nowhere; the left side grows back leftwards; Ctrl+F1 from a viewer leaves it in front.
- Settings (Python's `eeea03437`): **`navigator.ini`**, a departure from DN's binary `DN.CFG`, at
  `$XDG_CONFIG_HOME/navigator/` (else `~/.config/navigator/`; a relative XDG ignored), or `--config PATH`. nav's
  **`crate::settings`**: a `section!` macro declares each section (DN's setup records: `appearance`, `system`,
  `startup`, `interface`, `confirmations`, `editor`, `viewer`, `file_manager`, `panel_defaults`) as a `Copy` struct of
  `Reactive` fields plus its `Section` implementation (`fields` -> `FieldInfo` with doc, choices, `honoured`;
  `get`/`set`/`parse_into` over a `Value`; `to_bits`/`from_bits` map a cluster's bit *i* to name *i* of the
  section's `OPTIONS`-like lists, in the dialog's order). `SettingType` (bool, i32, String) parses and formats as
  Python's `Setting` does, warnings in Python's words. `Settings` (every section, unknown keys and sections kept as
  extras, `path`) with `load` (a bad value keeps its default and warns; a non-ini file is `LoadError::Format`),
  `render` (comment above each key; Python's `navml.coder.Coder`, never ported, only joins lines) and `save(path,
  section)` (one section re-reads the file first; a temporary renamed over it, `editor::save::temporary_in`).
  **The ini reader is by hand**, as `configparser` reads it; its `[DEFAULT]` section is an ordinary one here.
  Python's process-wide `SETTINGS` is **`settings::shared()`**, the thread's `Rc<Settings>`, as `history::shared`
  is, so each test starts from defaults; tests point **`settings::hooks::CONFIG_DIR`** at a directory of their own
  (Python's conftest sets `XDG_CONFIG_HOME`; the environment is the process's), and under `cfg(test)`
  `config_dir` panics without it rather than touch `~/.config`. `main`'s `load_settings(path)` writes the defaults
  if the file is missing and returns its complaints for `main` to print; `--theme`/`--palette`/`--glyphs`/
  `--dim-modal` now default to the file's and still win over it, never written back (`dim_modal(arguments,
  settings)`). What reads them: *Exit confirmation* (on by default) asks *Do you wish to quit Navigator?* first in
  `quit_asking`; Confirmations' erase single/multiple skip `DeleteDialog`, non-empty/read-only answer Yes unasked,
  *Create non-existing dir* (off by default) gates Copy's and Link's question; F3/F4 with the internal viewer or
  editor off raise nav's **`RunExternal { command }`** (`$PAGER`/`less`, `$EDITOR`/`vi`, `shell_quote`d), which the
  `Shell` runs as typed -- the manager is out of the tree while its command runs; the viewer's hex mode and wrap,
  the editor's tab size (at least 1, which only a hand-edited file can break) and vertical blocks, a new panel's
  `show_hidden`; the clock's and key bar's `visible` are bound in `Shell::screen`. Seven `widgets/shell/commands.rs`
  commands (Options > Configuration and Options > File Manager) open the markup+Rust dialogs of the new
  **`widgets/setup/`** group (`SystemSetupDialog`, `StartupDialog`, `InterfaceDialog`, `ConfirmationsDialog`,
  `EditorDefaultsDialog`, `FMSetupDialog`, `FMDefaultsDialog`): each seeds from its section in `build` and OK
  answers `settings::Changes` (section name and values; Editor/Viewer two sections); a label linked to a field's
  line is linked by the hand-written half; their identical `Widget` delegation is the group's `setup_dialog!`
  macro, `choice_index` the radio lookup. The `Shell`'s `setup_dialog` task applies the changes through
  `Waker::ask`, saves each section, and says *Cannot save the settings: ...* when it cannot. Taken early: the test
  half of Python's `c37485512` (the create-directory copy test ticks the box, and a test that it is created unasked
  by default), since Python's suite fails at `eeea03437`. Python's two Alt+X quit tests pass only because its
  `run_app` exits anyway; ours check the key did it, so they untick *Exit confirmation*. `main`'s palette choice is `is_dos_palette(settings)`,
  so it can be tested. Tests beyond Python's (mutations showed every one uncaught): the ini reader's case folding,
  `:` separator, continuation lines and repeated section; *Erase multiple files* deciding for tagged files; the
  non-empty and read-only auto-Yes; F3/F4 running `$PAGER`/`$EDITOR` with the internal viewer or editor off; the
  viewer's hex mode and wrap; the editor's tab size and vertical blocks; Editor/Viewer's blank-as-nought and floor
  of 1; an empty tag sign keeping the old one; the palette setting.
- Settings ini comments (Python's `c37485512`): each option's comment is on its own line at
  `settings::COMMENT_COLUMN` (44, characters as Python's `len`; a longer line two spaces after the value), each
  section's title under its header, and the reader cuts an inline comment (`INLINE_COMMENT_PREFIXES`, `#` or `;` at
  a line's start or after whitespace: `configparser`'s `inline_comment_prefixes`), so a value cannot hold ` #` or
  ` ;`. A line that was only a comment does not end a continued value; a blank one still does. Its test half came
  with the previous step. Tests beyond Python's (mutations showed them uncaught): a `#` not after whitespace stays in
  the value, a comment line inside a continued value, and a long option's two spaces.
- Interface settings honoured (Python's `031da6381` "Settings"): *Hide menu bar* (the bar's `inline_style` bound
  in `Shell::screen` to `dock: none` or `dock: top; basis: 1`, `Declarations` parsed once; `visible` while unticked
  or a menu is open, `MenuBar::current >= 0`; `shell.nml` now lists the console and desktop *before* the bar, which
  has `width: parent.width`, `height: 1`, so it floats over the desktop's top row), *ESC for user screen* (Esc the
  command line declined -- an empty line -- toggles the console from `Shell::on_key`), *Hide command line* (its
  `visible`, no keys from `on_key`, and the line's commands disabled in `Shell::enables`), *Auto hide command line*
  (shown only while the line holds text) and *Block insert cursor* (a `Shell` `:block_insert` state, a `Reactive`
  bound to the setting since a state must be one, and the sheet's `Shell:block_insert { caret: block }`, as the
  `Shell` answers the caret). One test beyond Python's (a mutation showed it uncaught): a hidden line takes no
  Ctrl+Enter name. The pty driver's `hiding` mode ticks three of them in the dialog and uses them.
- Use internal terminal (Python's `0665f8373`): System Setup's new *Use internal te~r~minal* (`system.internal_terminal`,
  on; not DN's) off is **Midnight Commander's Ctrl+O**: the shell gets the real terminal. navkit: `TerminalDevice::
  suspend`/`resume` (the screen and modes given back, still raw; `Terminal`'s `enter_modes`/`leave_modes`, a stop
  while suspended writes nothing) and `write_bytes` (`FakeTerminal` records `suspended`, `relayed`). A widget reaches
  only the tree, so **`Tree::release_terminal(borrower)`, `reclaim_terminal`, `write_to_terminal`** queue a
  `TerminalRequest` the application carries out after each message, as the clipboard's are; `is_terminal_released`
  answers as of the last request, and **`Tree::is_tty`** (set at start, `set_tty` for a test) is Python's
  `terminal.is_tty`. While lent nothing is painted, and reclaiming repaints whole. **crossterm decodes the tty
  itself**, so the input thread switches to raw `poll`/`read` on crossterm's fd while lent (`RawInput`, shared
  atomics; it waits for the loop to handle each read, so the read after the key that ends the loan is decoded); a
  key crossterm decoded just before is spelled back with `encode_key`. **Known difference**: bytes after the
  reclaiming Ctrl+O *in the same read* are dropped, since crossterm cannot be fed bytes (Python feeds them to its
  parser). nav: `Subshell::start_relay`/`stop_relay`/`relay_input`/`take_relayed` (Python's `relay` callable is a
  buffer the `Console` drains into `write_to_terminal` after each step; a `Relayed` state; the screen's answers are
  not written while relayed), and `Subshell::written`, a recorder that stands in for the process as Python's tests'
  `_Pty` does (`is_running`, `send_next`). The `Console` has `relayed` and `full_size` (bound by the `Shell` to its
  own size), `follow_size_now`, `drain_relay`, and raises **`ShellExited`** on the shell's exit, which the `Shell`
  answers with `end_relay`. The `Shell`'s free `relay_terminal`, `relayed_input` (Ctrl+O as `0x0f` or kitty's
  `CSI 111;5u` takes it back unless a command runs) and `end_relay`; `toggle` tries the relay first; `run_command`
  runs on the real terminal and `command_finished` takes it back; `follow_shell` is split out. Tests beyond Python's
  (mutations showed them uncaught): navkit's painting, repaint, spelled-back key, raw write and suspend; nav's
  prompt relayed, a command after typing at the relay, the echo still cleared, a busy shell, no second loan, a
  running command's Ctrl+O and kitty's, the panel following, `ShellExited` with and without a loan, the pty's size.
  The pty driver's modes may preset `navigator.ini`; its `relay` mode lends the terminal, runs `echo hi` there and
  comes back.
- Exit dialog (Python's `21dffef66`): with *Exit confirmation* ticked, Alt+X asks through nav's markup+Rust
  **`ExitDialog(Dialog)`** (`widgets/shell/exit_dialog/`, `buttons: "yes-no"`, focus on *Yes*, the *Don't ask again*
  box after the buttons) in place of the bare yes/no `Dialog`. *Yes* answers **`ExitAnswer { ask_again }`** (Python's
  `{"ask_again": bool}`; a struct, since *No*'s answer is already `false`); unticking it sets
  `confirmations.exit` off and saves the `confirmations` section, a write that fails being ignored as Python's
  `suppress(OSError)`. One test beyond Python's: the focus order. The pty driver's `dontask` mode ticks the box and
  quits; both sides write `exit = no`.
- DOS leftovers removed (Python's `dea3e2203`): what only meant something on DOS goes. Settings: `fast_execution`,
  `advanced_copy`, `enable_blinking`, `sleep_when_inactive` (and `StartupData::TIMESLICING`), `alt_difference`,
  `ctrl_difference`, `keep_descriptions`, `drive_line`, `quick_search` (and `FMSetupData::QUICK_SEARCH`) and
  `description_files` are gone; **`settings::OBSOLETE`** names them per section and `Settings::load` drops them
  quietly (not kept as extras, so a save leaves them out). `flush_buffers` is *Sync after copying*, `LINE_DIVISORS`
  leads with `lf`, `SORT_BY`'s `group` is `type`, `LEFT_PANEL`'s `drive` is `files`. The System, Startup and FM
  Setup dialogs lost those boxes (FM Setup its *Quick search* radios and description field, so its hand-written half
  links no caption now) and shrank; Editor/Viewer and New Manager defaults relabelled. **Masks are POSIX globs**:
  `filetypes::matches` folds no case and `*.*` needs a dot (colouring by extension still folds it);
  `SelectDialog::DEFAULT_MASK` is `*`. `DirEntry::display_date` is `DD-MM-YYYY hh:mm`, the Date column 16 wide.
  The prompt that stands in for the shell's is `<dir>$`. The read-only question says *write-protected*; the
  viewer's third filter is `{Printable}`, F4's title `Hex/Text/Dump` (so the viewer's key bar now fits F10 Menu),
  XLat is *Encoding...*; *ASCII Table* is *Character table* in both menus, *Edit DOS Environment* *Edit
  environment*; the main menu lost its DOS-only entries and every archiver; `ToggleDescriptions`, `PhoneBook`,
  `Reanimate` and their keys are gone (the key bar's Ctrl row gains *Y Show*). `BREAK_CHARS` lost `^Z`, the command
  line's `SEPARATORS` lost `\`. The golden desktop is Python's again (`.$`). Earlier bullets that name the old
  spellings describe the code as it was then. Tests beyond Python's (mutations showed them uncaught): LF first in
  the line divisor, a name inserted after a backslash, Ctrl+Right through a `^Z`; the owner-before-attributes test
  now runs at 50 columns, where the wider date leaves room. The pty driver gained `fmsetup` and `detailed`.
- Renamed choices (Python's `6ef09beb1`): the `section!` macro takes an optional `aliases = &[(OLD, NEW)]` after
  `choices` (Python's `Setting(aliases=)`), applied by `parse_into` through `resolve_alias` -- trimmed, case
  ignored, as a choice is matched -- so an older `navigator.ini`'s `sort_by = group` and `left_panel = drive` load
  as `type` and `files` without a warning and are written back new. Not shown in `FieldInfo`, as Python's comment
  does not list them. The pty driver's `aliases` mode starts from such a file and saves New Manager defaults.
- Already running (Python's `f500f2031`): `nav` refuses to start under navkit's `process::MARKER` (`NAVIGATOR`,
  which the console sets on every child), after `--version`, `--help` and `--list-themes` and before the settings
  are loaded: *Navigator is already running in this terminal; press Ctrl+O to return to it*, exit 1. An empty
  value does not count (`is_marked`), so `NAVIGATOR= nav` forces it. `main` now only reads the process and calls
  **`run(arguments, inside)`**, so the test passes `inside` rather than setting the environment, and shows nothing
  started by the settings file not being written; Python's conftest fixture that clears the marker has no
  counterpart, since no Rust test reads it. One test beyond Python's: the empty marker. A mutant that drops the
  refusal hangs the test (Navigator starts with no terminal), so kill its test process to count it caught.
  Checked on the real binaries: both print the same line and exit 1, and both list eleven themes.
- SQLite database (Python's `301ea04a8`): **`navkit::database`**, its schema half always compiled (navml-build
  runs it) -- `Kind` and `KINDS` (`String`, `i64`, `f64`, `bool`, `Vec<u8>`, `SystemTime`, `PathBuf`: Python's
  `CODECS` as Rust types), `Literal`, `Field`, `Index` (borrowed, so a model's are `const`), `ddl_for`,
  `fingerprint` (a hand-written `navkit::sha256`, std having none; Python's to the bit, so the history table's is
  `b1c0f09837ffbc20` on both sides), `float_repr` (Python's `repr`) -- and behind the opt-in **`database` feature**
  (`rusqlite`): `Database` (`&self` throughout, the connection borrowed per statement, so a `transaction(|| ..)`
  closure can use the models; a savepoint inside another; an `Err` or a panic rolls back and, at the top, forgets
  the cached fingerprints; `ensure::<M>`, `schema_of`, `rows`, `execute`, `insert`, `trace` -- rusqlite's
  `trace_v2`, Python's `set_trace_callback`), `migrate::<M>`, `Value` (a parameter or column, `From` the field
  types), `Column` (encode/decode per type), `Row`, `Query<M>` and `Model`. Python's process-wide `DATABASE` is
  **`database::shared()`, the thread's `Rc<Database>`**, as `history::shared` is, so each test starts with an empty
  `:memory:` and the conftest fixture has no counterpart. Python's keyword queries become strings and slices:
  `M::filter("title__gt", "b")`, `filter_in`, `filters(&[("text", v.into())])`, `order("-seq")`, and `get`/`count`/
  `delete_where`/`upsert` take `&[(&str, Value)]`; a builder cannot fail, so the first unknown name or operator is
  kept and the method that runs the query answers `DatabaseError::Model`. A `SystemTime` is stored as UTC
  ISO-8601 with its offset (`iso_utc`, `parse_iso`; Python's naive `isoformat()`), and so is `_navml_schema.migrated`.
  **A model document** (navml-build's `model`, dispatched by `build::compile_document` before the resolver: a
  root with a `field` line) -- the parser's `field name: Type [= literal]`, `index`/`unique name: a, b`
  (`Directive::Field`/`Index`, `MODEL_DIRECTIVES`, `read_literal` for Rust literals in place of `ast.literal_eval`,
  an index name checked apart from the struct's), a type `Option<..>` for Python's `| None` (`Some(5)` its default),
  `SystemTime`/`PathBuf` imported; the base must be imported from `navkit::database::Model`. The generated
  `<stem>_nml.rs` is the struct itself (`id: Option<i64>` and the fields, derived `Debug, Clone, PartialEq`), its
  `Default`, and `impl Model` with `TABLE`, `FIELDS`, `INDEXES`, `DROPPED`, `ddl()` and `schema()` as literals; the
  hand-written `<stem>.rs` `include!`s it and adds an inherent `impl`. Python's `.pyi` stub has no counterpart.
  navml's **`models/`** library holds `HistoryEntry` (`table: "history"`; `remember`, `texts`), and
  **`HistoryStore` is the database** (`limit` only, so every store shares the lists; `Entry`, `Data`, `to_data` and
  `load_data` gone; a database error panics where Python's exception propagates). nav: `settings::state_dir`
  (`$XDG_STATE_HOME/navigator`, else `~/.local/state/navigator`; `hooks::STATE_DIR` for a test, a panic without),
  `database_path` (`DATABASE_NAME` `navigator.db`), `--database PATH`, and `main`'s `open_database`, after
  `load_settings`: a file that will not open costs the session its histories (`nav: PATH: ERROR; remembering
  nothing this session`), not its start. Tests: navkit's `tests/test_database.rs` (a `model!` macro writes the
  models Python's `model()` builds), navml-build's `tests/test_nml_model.rs`, and navml's `tests/test_nml_model.rs`
  over the `tests/markup/note.nml` fixture (Python's end-to-end test, which imports what it built). Tests beyond
  Python's (mutations showed them uncaught): a nullability, default or kind change alone rebuilds, an index added
  alone is made, a rebuild keeps a column only a newer model names, a panic rolls back, a rolled-back migration is
  forgotten; nav's state directory and `open_database`. Equivalent mutants left: the `ensured` set (the fingerprint
  lookup answers the same, only slower), `order` in the bulk-delete test, an upsert re-writing its own key, an
  `f64` decoded from an integer. The pty driver's `history` mode runs each side twice in one HOME: F7's history
  survives the restart. `nav` now links libm (SQLite's), which glibc is and `build.sh` already allows.
- View/Edit history (Python's `ab1f02144`): **Alt+PgDn / Alt+PgUp are DN's *File View History* and *File Edit
  History*** (nav's `ViewHistory`/`EditHistory` in `widgets/shell/commands.rs`, the application's table, Utilities >
  File View/Edit History). nav's first models, `navigator/src/models/` (`view_record/`, `edit_record/`: path, pin,
  seq, the window's rectangle on its desktop's size, and each window's own state); Python's `FileRecord(Model)` base
  is **`models::file_record::FileRecord`, a trait over `Model`** -- a Rust model's base is the trait the generated
  half implements -- whose hand-written halves say where `path`/`pinned`/`seq` are and give a `Placement`, and get
  `ordered`, `find`, `store(path, values)` (`MAX_RECORDS` 20 then, a pin kept), `toggle_pin`, `forget`, `swap`; `key_of` is
  `std::path::absolute`. **`crate::file_history`** (Python's module): `Placement`, `window_values(&Window)` (a zoomed
  window records the rectangle its zoom set aside: navml's new `Window::restore`/`set_restore`), `scaled`
  (`AdjustToDesktopSize`, `MIN_WIDTH`/`MIN_HEIGHT`), `place_window`, `open_viewer(tree, desktop, path,
  Option<ViewMode>)`, `open_editor`, `remember_windows`, and `recorded` (a database error panics, as
  `HistoryStore`'s). `FileWindow`/`EditWindow` gained `remember_history(&self, tree)` and `recall_history(tree, id,
  ..)`; **Python's overridden `close` is each window's `unmounting`** (every route ends in the desktop removing it,
  before the parent is cleared), and Alt+X is `Navigator::on_stop`'s `remember_windows`, since stopping unmounts
  nothing. `FileWindow::insert_for` takes an `Option<ViewMode>` (none is the viewer's *Hex mode*; F3 passes none,
  As Text/As Hex theirs, which win over the record's); `ViewMode::name`/`named`/`ALL` are Python's mode strings.
  Rust-only **`FileRecordList`** (`widgets/shell/file_record_list/`, a `ListViewer` embedder; Python's model class
  is a `HistoryKind` enum; `■`/`+` for a pin; Space/Insert, Delete, Shift+Up/Down, Left/Right; Enter emits
  `ChosenEvent` with the path as data) and markup+Rust **`FileHistoryDialog(Dialog)`** (`insert_for(tree, frame,
  kind, title)`, OK answers `Answer::of(String)`, *Delete record* ending it with the last record); the `Shell`'s
  `file_history` task refuses with *Set the interface option "Track ... history" ON first*, shows nothing for an
  empty history, and opens the answer on the shell's desktop. Interface's `track_editing`/`track_viewing` are on and
  honoured. Tests: `navigator/src/tests/file_history.rs`; beyond Python's (mutations showed them uncaught) the tab
  order and Open's answer, Shift+Up/Down, Left/Right and the pin mark, *Delete record* on the last record, `swap`,
  the minimum size, a zoomed viewer unzooming to its old rectangle, a too-wide one cut to the desktop, an editor
  recorded on quit, vertical blocks and the sideways scroll, and what a viewer gets back (wrap; a bad filter and hex's
  `x_delta` reset). Equivalent mutants left: the cursor clamp (`seek` clamps it), `scaled`'s `width <= 0` guard
  (the minimum refuses it), the list's inert guard (an inert list loses the keyboard). The pty driver's `filehist`
  mode runs twice in one HOME: the second run opens each file from its list as it was left.
- View/Edit history limit setting (Python's `1117760b3`): Interface's **`history_size`** (50, a departure from DN's
  fixed 20; `[interface]`) sizes every history. `models::file_record::history_limit(size)` (at least one) replaces
  `MAX_RECORDS` in `FileRecord::store`, and the `Shell` tells navml's `history::shared()` store its `limit` from an
  effect registered in `mounted` (Python's `_size_histories`), since navml knows nothing of nav's settings.
  `InterfaceDialog` is two rows taller, with a `MaskedField` *~H~istory size* (`999`): seeded `{:03}`, a blank place
  read as nought, nought kept as one, an unreadable entry the current size. Python's conftest resets `HISTORY.limit`
  around each test; each Rust test has its own thread, so its own store. One test beyond Python's (mutations showed
  them uncaught): nought typed keeps one, nothing typed keeps the old size, `history_limit`'s floor. The pty driver's
  `histsize` mode types 7 in the dialog; both sides write `history_size = 7`.
- Alt+F1/Alt+F2 (Python's `028ffa553`): **bookmarks stand where DN's drive letters stood**, a departure: Alt+F1,
  Alt+F2 and Alt+C (nav's `ChangeLeft`, `ChangeRight` -- untitled -- and `ChangeDrive`, in Manager's `keys:` block;
  Manager > Bookmarks left/right) open a box of bookmarked directories over that panel, its own
  selected, the last entry *Add this folder* or *Remove this folder* (a removal reopens the box on the same row).
  nav's **`crate::bookmarks`** (`key_of`, `read_user_dirs` -- with a hand-written `shell_words` for `shlex.split`
  --, `Places` for Python's `default_bookmarks` keywords, `Places::of_this_user` with `getpass.getuser`'s order,
  `default_bookmarks`, `seed_bookmarks(Option<&[PathBuf]>)`, `bookmarks`, `find_bookmark`, `add_bookmark`,
  `remove_bookmark`; database errors are `Result`s, `main` printing `nav: bookmarks: ..` after `open_database`) and
  the models **`Bookmark`** (`bookmarks`: path, seq) and **`Marker`** (`markers`: name; `"bookmarks seeded"` keeps an
  emptied list empty). navml's Rust-only **`PopupMenu`** (`widgets/menu/popup_menu/`, Turbo Vision's `TMenuPopup`):
  a modal full-screen layer like `MenuSession` holding one **`PopupBox`** (a `MenuBox` embedder whose command-less
  item is enabled unless `disabled`; `MenuBox::paint(.., enabled)` and `MenuBox::new` split out for it, since a
  Rust embedder cannot override `enabled`); `PopupMenu::with(tree, menu, at, current, behind)`, `insert` an empty
  one, `measure`, and `execute(waker, make)` as `Dialog::execute`, answering the chosen item's id -- **the popup owns
  its menu and discards it with itself**, so a caller compares against ids it noted. `unmounting` answers `None`.
  `menu_session::letter` is `pub(crate)` for it. The Manager's `bring_side` (shows a hidden side, gives the tree or
  quick view's place back) runs in the handler; `choose_bookmark(waker, manager, panel)` is the spawned loop, built
  through `Waker::ask` with `navkit::reactive::flush_effects()` for Python's `panels.arrange()`; `bookmark_menu(tree,
  rows, bookmarked, home)` takes the home directory where Python's test monkeypatches `Path.home`. Python's tests
  are `navigator/src/tests/bookmarks.rs`; tests beyond Python's (mutations showed them uncaught): `user-dirs.dirs`'
  `$HOME` alone, a relative value, a repeated name; sorted mounts; `~` only at a name's end; past the 34 marked
  keys; no line without rows; the box's keys and Ctrl+letter; a click chosen on release and a press outside; the
  placement on the panel (a side just brought back included) and the clamp to the screen; popup and menu leaving
  the arena, also when taken down another way; the row kept after a removal; Alt+C on the right panel. Equivalent
  mutants left: End setting the selection to 0 (stepping back wraps to the last all the same) and `flush_effects`
  (the loop has run the layout effect before the task's call; kept for Python's `arrange()`). The pty
  driver's `bookmarks` mode seeds, adds, shows Remove and removes.
- Bookmarks enhancements (Python's `3129850c3`): **a `MenuBox` opened shorter than its entries scrolls** (a
  departure; a box at its measured height never does, so the bar's menus paint as before): `MenuBox::top` (a `Cell`,
  derived while painting), `rows`, `scroll`, `page`, and Python's `move` as **`move_selection`** (a keyword); the frame
  carries the scroll bar's `▲`/`▼`, and `entry_at` reads through the window. `PopupMenu` cuts its box to the screen's
  height too, PgUp/PgDn page and the wheel moves one entry without wrapping, and **`PopupMenu::keys`** (set after
  `with`) close the box on the selected entry: **`execute` answers a `PopupAnswer { chosen, pressed, selected }`**,
  where Python reads `pressed` and `selected` off the popup after it is gone. nav: `Bookmark` gained `label`;
  `crate::bookmarks` gained `Places::run_media` (`/run/media`), `mount_directories` (shared with the first set, now
  with `/run/media/$USER`), **`mounted_places(mounts, places)`** (`/proc/self/mounts` read as bytes, its octal
  escapes undone by hand, direct children of the mount directories only, `/media/$USER` itself left out; without the
  table every mount directory), `mounted_now()` with a thread-local **`bookmarks::hooks::MOUNTED`** where Python's
  tests monkeypatch `mounted_places` (the box tests set it empty), `label_bookmark` and `move_bookmark` (two `seq`s
  swapped and saved in a transaction). The box lists what is mounted and not bookmarked below the bookmarks (a line
  between), opens on whichever entry the panel is at, shows a label in place of the path with the path in the key
  column; Ctrl+Up/Ctrl+Down (`MOVE_BOOKMARK_KEYS`) move the selected bookmark and reopen on it, F2
  (`LABEL_BOOKMARK_KEY`) asks markup+Rust **`BookmarkLabelDialog(Dialog)`** (`widgets/manager/bookmark_label_dialog/`,
  OK answering the stripped label, so `""` takes it away and Cancel keeps it; its text selected), Del
  (`DELETE_BOOKMARK_KEY`) removes it; on a mount the three pass by. `bookmark_menu` takes the mounts. Tests: navml's
  `test_menus.rs` gained Python's four; nav's `tests/bookmarks.rs` Python's eleven, and the earlier over-tall-box test
  now expects the box cut to 24 rows. Beyond Python's (mutations showed them uncaught): a top past the last full window
  drawn back, a move onto a closing line turning back, PgUp and the wheel up, a mount listed twice, Del on the last
  bookmark, no line above mounts without bookmarks, typing replacing the label's text. The pty driver's `bookmarks2`
  mode adds, moves, labels (the dialog shown) and deletes.
- Bookmarks icon (Python's `0997f4267`): **a bookmarked directory is marked in the panel's gutter** -- the Nerd
  tier's `icons::BOOKMARKED_FOLDER` (U+F02E, `nf-fa-bookmark`; `icon_for` gained `bookmarked`, beating the type and
  the hidden folder, never `..`; callers without one pass false), else `Panel::BOOKMARK_MARK` `♦` in place of the
  type mark, the ASCII tier keeping its marks; a tag still wins. `Panel::is_bookmarked` joins the panel's path and
  the name as they are and asks **`bookmarks::bookmarked_paths()`**, a thread-local set kept with the connection it
  was read from -- navkit's new **`Database::generation`** (bumped by `close`, so by every `open`; Python compares the
  connection object) -- refreshed by `bookmarks()` and forgotten by add, remove and a seed. Tests beyond Python's
  (mutations showed them uncaught): the set read between an add and a remove, and `..` unmarked under a bookmark
  spelling the parent with `..` (a key keeps it, as `Path.absolute` does). Equivalent mutant left: the seed's own
  forget (its `add_bookmark` calls forget already). The pty driver passes `NAVKIT_GLYPHS` through; its
  `bookmarkicon` mode bookmarks the right panel's `alpha` and the left row shows the mark, under both tiers.
- Setting to store view/edit position (Python's `1f3a701ec`): Interface's `store_editor_position` and
  `store_viewer_position` are honoured and on by default; off, `EditWindow::recall_history`/`FileWindow::recall_history`
  bring back only the modes (overwrite and vertical blocks; mode, wrap and filter) and leave the window where it
  opened, the text at its top. The Track pair's comments now say *modes restored*. Tests beyond Python's (mutations
  showed them uncaught): the window stays zoomed, not the record's rectangle scaled (the record unzoomed, since its
  `zoomed` defaults true), for the viewer and the editor. The pty driver's `nostore` mode is `filehist` with both off.
- Wiring inactive settings (Python's `69d1ea639`): seven more settings are honoured. Editor's *Auto indent* (`FileEditor`'s
  `new_line`); File Manager Setup's *Space toggles* (`Shell::enables` of `ToggleMarkBySpace`), *BS upper dir* and *Del
  erases* (`Manager::enables` of the `by_key` `GoParent`/`Delete`: Shift+Backspace, Ctrl+PgUp and F8 unaffected),
  *Column titles* (a free `follow_column_titles(view_mode, header)`, an effect from `Panel::mounted` and called by
  `cycle_view_mode`; the dividers stay), *Tag character*/*Tag sign* (**`Panel::tag_char` is now `Option<char>`**, None
  off -- Python's `""` --, the sign's first character, `√` for empty, `+` on the ASCII tier for a non-ASCII sign); New
  Manager defaults' *Files highlight* (`row_style`), *Current file* and *Selected files* (`footer_text`), read live by
  every panel. *Info divider* stays unhonoured. The settings tests' `config_in` is `impl Drop + use<>`, so a fixture
  can return it beside the directory. Tests beyond Python's (mutations showed them uncaught): Shift+Backspace still
  goes up, an empty sign and the ASCII tier, the heading not painted. Equivalent mutant left: the heading's
  `header > 0` guard (the first row paints over it). The pty driver's `wired` mode presets six of them.
- Copy flush buffer (Python's `81ab3c4b1`): System Setup's *Flush buffers* is honoured. `CopyRequest` gained `flush`
  (`CopyDialog::accept` reads `system.flush_buffers`; `CopyRequest::new` is false), and the copier `fsync`s each file it
  wrote (`File::sync_all`) before it counts as copied -- so before a move deletes its source; a failed sync fails the
  file, as a failed write does, and `EINVAL`/`ENOTSUP` (a file system with nothing to flush) is no failure. Python's
  monkeypatched `os.fsync` is `filecopy::hooks::SYNC` (calls counted, an errno answered instead); the tests' `copy` is
  `copy_flushing(.., flush)` with false. One test beyond Python's (a mutation showed it uncaught): `ENOTSUP` as well as
  `EINVAL`. The pty driver's `copyflush` mode copies `one.txt` into `alpha` and erases the copy again.
- Backspace unindent (Python's `6296d29a1`): Editor's *Backspace unindents* is honoured: `FileEditor::unindent`, tried first
  by `delete_back`, takes Backspace in a line's leading blanks (the cursor on a character's start, not inside a tab;
  past the end only of an all-blank line) back to the indent of the nearest line above with text that is shallower,
  else column 0, deleting the blanks between and padding with spaces where a tab overshoots; a `Merge::Back` group, so
  one undo takes a run back; past the end of a blank line it only moves. Tests beyond Python's (mutations showed them
  uncaught): Backspace at the margin still joins, inside a tab it takes the tab, a blank line above is skipped, a
  move-only unindent leaves the text unmodified, one undo takes back two. Equivalent mutants left: the past-the-end
  half of the blank check (`before` is then the whole line), `keep`'s `<=` (one blank more deleted, one space more
  padded), and the move-only branch's `<=` (an empty delete records nothing; only the seal differs). The pty driver's
  `unindent` mode types an indented run in `one.txt`, unindents twice and undoes.
- Line divisor option (Python's `1f96aa60e`): Editor's *Line divisor* is honoured: a text with no line break yet
  (a new file, an empty one, a single line) takes the terminator it names (`editor::document::NEWLINES`, read with
  `newline_named`), set by `FileEditor::open` as the document's `newline`; a file with breaks keeps its most common
  one. `FileEditor::newline` reads it, for the tests. One test beyond Python's: a single line without a break takes
  the setting. The pty driver's `divisor` mode presets CR+LF, adds a line to `one.txt`, saves, shows it with `od -c`
  and puts the fixture back.
- Shift+F4 new file (Python's `7da73addf`): **Shift+F4 is DN's `cmXEditFile`** (nav's `EditNamed`, now handled by
  the `Manager`; File > Edit > Edit new file). Markup+Rust **`EditFileDialog(Dialog)`** (`widgets/editor/edit_file_dialog/`,
  shaped as `MkdirDialog`: one field, history `"editfile"`, OK answering the stripped name or a cancel);
  `manager::edit_named(waker, manager, desktop, directory)`, spawned with the active panel's directory taken first,
  joins the name to it after `filecopy::expand_user`, read as Python's `Path` reads it (its components collected: no
  trailing `/`, no `.`), refuses a directory (*Is a directory*) or a missing parent (*No such directory*) in a
  *Cannot edit file* box, and opens `open_editor(.., new = true)`, so saving creates the file; with *Internal editor*
  off it raises `RunExternal` with `$EDITOR` (Python's `run_external(.., path)` is the free `run_external_on`).
  Tests beyond Python's (mutations showed them uncaught): the menu entry's command, the directory's prompt, `./` and a
  trailing `/` read away (saved, since `PathBuf` equality already ignores them), `~`, and `$EDITOR`. The pty driver's
  `editnew` mode is refused on `alpha`, opens and abandons `fresh.txt`, and shows the history.
- System clipboard (Python's `984287987`): System Setup's *Use system clipboard* is honoured and on by default (a
  departure: DN's was off). navkit's **`Tree::system_clipboard()`** (a `Reactive<bool>` handle, true; Python's
  `Application.system_clipboard`, the tree's since a widget reaches only the tree) decides what the application does
  with a copy or paste request: off, `Application::copy_to_clipboard` only keeps the text (its private
  `private_clipboard`, one per `primary`, kept either way, so switching off still has the last copy) and
  `request_clipboard` posts it back as an `Event::Paste`, nothing if empty; a paste the terminal makes on its own is
  still the desktop's. The `Shell` sets it from an effect registered in `mounted` (`Shell.choose_clipboard`, Python's
  `_choose_clipboard`). Python's tests call the application; ours go through `Tree::copy_to_clipboard`/
  `request_clipboard`. One test beyond Python's: an empty private clipboard pastes nothing. The pty driver's
  `privclip` mode copies in F7's field with the setting off and pastes it into the next.
- System clipboard, the editor's (Python's `38ac6d818`): **the editor has a stream block and the clipboard**.
  `editor::document::shifted(pos, kind, start, end, stay)` (an `EditKind` for Python's `"insert"`/`"delete"`;
  `stay` keeps a block's end from swallowing what is typed at it) and `string_of` (an escaped byte as U+FFFD, for
  the clipboard). `EditBuffer::listeners` (`Listener`, a boxed `Fn(EditKind, Pos, Pos)`) hears every primitive change,
  undo's included; `EditBuffer`'s `Debug` is by hand for them. `FileEditor::block: Reactive<Block>` (`Option<(Pos,
  Pos)>`) is followed through a listener (`follower`, attached by `followed` at `new` and `open`); Python's
  `_marking` decorator is `FileEditor::command` wrapping `run`, reading the movement's `extend` through the
  `movements!` macro's generated `movement_extend(&dyn Any)`. `mark_pos`, `extend_block`, `block_text` (LF breaks),
  `delete_block`, `block_columns` (one cell past a line whose break is in the block), painted in the `selected`
  part. The commands `ClipboardCut`/`ClipboardCopy`/`ClipboardPaste`/`ClearBlock` (Shift+Del, Ctrl+Ins, Shift+Ins,
  Ctrl+Del; the Edit window's Editor > Edit entries) need the tree, so `clipboard_command` runs them from
  `on_custom_event` through `Tree::copy_to_clipboard`/`request_clipboard`; cut, copy and clear are enabled only with
  a block. Tests beyond Python's (mutations showed them uncaught): typing at the block's start, Shift+Left then
  Shift+Right, an undone delete before the block, the break's painted cell, the menu's four commands. Equivalent
  mutants left: `mark_pos`'s clamp (`index_at` never answers past the line) and `open`'s clearing of the block (an
  editor is opened once). The pty driver's `editblock` mode marks, copies, pastes, clears and cuts in `one.txt`
  with the private clipboard and abandons it.
- Mouse select (Python's `0f3a802c5`): **the editor marks with the mouse**. A left press places the cursor
  (`FileEditor::point`, held inside the rows), unmarks, focuses and captures the mouse (`Tree::capture_mouse`);
  Shift+press extends the block as a Shift+movement does, keeping its far end. A move while held marks from the
  fixed end (`drag_from`, an `Rc<Cell<Option<Pos>>>` since the editor is `Clone` over handles; `mark_to`), scrolling a
  line past the top or bottom row; the release makes the block the primary selection (`copy_primary`). A double click
  marks the word between two `BREAK_CHARS` (`mark_word`, nothing on a break) and leaves the cursor after it; a middle
  press asks for the primary selection. Python's tests call the handlers directly; ours do too, polling the handler's
  ready future once (`answered`), since `awaited` cannot nest in the loop's runtime. Tests beyond Python's (mutations
  showed them uncaught): focus and capture, a Shift+click back inside the block, scrolling up and down while dragging,
  a move after the release, a double click on a blank, the cursor after a double click and the drag it ends.
  Equivalent mutant left: the press's `x.max(0)` (`go_column` clamps the column). The pty driver's `mousemark` mode
  drags, double-clicks `txt` and middle-pastes it with the private clipboard (text compared, not colours).
- Persistent blocks (Python's `e01f05e55`): Editor's *Persistent blocks* is honoured (on by default). Off, a
  movement without Shift unmarks (in `FileEditor::command`, Python's `_marking`), typing, a paste, Enter and Tab
  replace the block (`begin_replacing`: the block deleted in the same undo group as what replaces it, after sealing
  the run before it; Tab recomputes its stop from where the block began), and Backspace and Del take the block alone
  (`deleting_block`). Tests beyond Python's (mutations showed them uncaught): Enter and Tab replacing the block, and a
  replacement after typing kept apart from it -- reached through a double click, the one way to mark without a
  movement sealing the run (navigator's tests' `mouse_then`). The pty driver's `nopersist` mode replaces, unmarks,
  deletes alone and undoes in `one.txt`, then abandons it.
- Vertical blocks (Python's `43a6c9bf2`): **the editor has column blocks**, switched by Editor > Options > *Vertical
  blocks* (nav's `VerticalBlocks`, handled and ticked by `FileEditor::checks`; the setting seeds it). One kind is
  marked at a time: `FileEditor::column_block` (`Corners`: two `(line, col)` screen cells, the one marking started
  from first) beside the stream `block`, `rectangle()` (top, left, bottom, right; columns end-exclusive) and
  `has_block()`. Python's duck-typed ends are a private `End` (`Place(Pos)` or `Cell(line, col)`): `here`,
  `block_ends`, `set_block` (nothing if no column wide), `unmark`, so Shift+movement, Shift+click, a drag and a
  double click serve both kinds. `editor::columns::span(line, left, right, tab)` is what a rectangle holds of a line
  (a tab or wide character belongs to the column it starts in); `column_pieces` pads each to the width,
  `block_text` drops the padding, `take_block` deletes each line's span, and the follower moves a rectangle by whole
  lines only. A copy of a rectangle is remembered in the thread-local `COLUMN_CLIP` (Python's module dict), so a
  paste of exactly that text goes back in as one (`insert_rectangle`: short lines padded, lines added past the end,
  a piece with nothing after it left off, the cursor at the top-left). Tests beyond Python's (mutations showed them
  uncaught): a rectangle no column wide marks nothing, a short line's padding pasted before text, padding alone
  left off at a line's end, a tab straddling the left edge never cut, only the rectangle's lines painted, a movement
  without persistent blocks and a click unmarking a rectangle, a double click marking a rectangle and copying it.
  Equivalent mutants left: the follower's guard on a line break (a same-line edit moves no line), `open`'s unmark
  (an editor is opened once), `insert_rectangle`'s final cursor move (nothing it inserts moves the cursor), and
  `span`'s `first.unwrap_or(index)` (`first` is always set once a column reaches `right >= left`). The pty driver's
  `columns` mode types three lines, marks, copies, pastes, cuts and undoes a rectangle.
- Column blocks (Python's `649362acf`): **a key may be a chord**, WordStar's two keys written with a space
  (`"ctrl+k b"`). navkit: `parse_key` spells each key of one, `key_label` labels each (`Ctrl-K B`), `checked`
  refuses a table binding a key both alone and as a chord's start (either order, in Python's words), and
  `chord_prefixes(table)`. **`Tree::chord()`** (Python's `Application.chord`; the tree's, as the modifiers are, and
  shared with every geometry as **`Geometry::tree_chord()`**, a `TreeCells` cell, so a binding can show it) holds
  the keys pressed so far; **`Tree::chord_key(event)`**, which the application calls before its own table and
  `on_key`, looks a key up in the application's table (not past a modal) and the focus path's, nearest first (the
  scope alone with nothing focused): a completed chord runs through `Tree::run_command`, a prefix is held, and a key
  completing nothing is swallowed with the chord; a key with no name passes. nav: fourteen commands in
  `widgets/editor/commands.rs` (`MarkBlockStart` .. `GoBlockEnd`), the editor's Ctrl+K and Ctrl+Q tables from a
  `wordstar!` macro (Python's `_wordstar`: every spelling a `concat!`, since a table's keys are `'static`; the Ctrl
  form for a letter only), handled by `FileEditor::block_command` and enabled only with a block (but the marking
  ones), and the *Block* and case menus' commands. Marking: `ordered_ends`/`set_ordered` over `End`, `mark_end` with
  a `half_mark` (an `Rc<Cell>` an edit clears through a second buffer listener, and `unmark` too), `mark_line`,
  `go_block_end`; editing: `duplicate_block` (^K C; `copy_block` is the clipboard's), `move_block`, `block_lines`,
  `indent_block`, `unindent_block`, `recase` (runs of real characters through `str::to_uppercase`/`to_lowercase`
  or `capitalized`, Python's `[^\W_]+` read as `char::is_alphanumeric`); `insert_rectangle`'s loop is
  `put_rectangle`, and `mark_word` marks at the cursor (the double click points first). The info line ends in the
  pending chord (`pending_chord`, ` ^K`), a departure as Python's. Tests beyond Python's (mutations showed them
  uncaught): navkit's application chord under a modal, the root's chords with nothing focused, a nameless key, a
  chord's label; nav's half mark dropped by an edit and by unmarking, a second start replacing the first, ends the
  wrong way round (stream, and a column block below or left), ^K L on an empty last line and an empty rectangle, a
  copied rectangle marked, ^K V inside a block leaving the cursor (Python's test passes on the mutant: moving a
  block into itself gives the same text), ^K V later on the block's own line, ^K I passing an empty line, a disabled
  ^Q K not ending the typing run, ^K T on no word unmarking. Equivalent mutants left: ^K C's final cursor move (the
  copy goes in at the cursor), `block_lines`' `end.line > start.line` (a block on one line cannot end at index 0)
  and `recase`'s restoring the rectangle (an edit within a line moves no column block). The pty driver's `chords`
  mode marks, upper-cases, copies and goes to a block with ^K and ^Q in `one.txt`, then abandons it.
- Insert date/time (Python's `1477fe281`): ^Q D and ^Q T (nav's `InsertDate`, `InsertTime`; Editor > Misc > Insert
  date/time) insert `fileattr::DATE_FORMAT`/`TIME_FORMAT` at the cursor (`FileEditor::insert_now`: inserted even in
  overwrite, replacing the block with *Persistent blocks* off). The clock is navml's `datetime::today`/`now`, which a
  test pins with `set_clock` where Python monkeypatches `_now`. Tests beyond Python's (mutations showed them
  uncaught): the date replacing the block, one undo taking the date alone back. Equivalent mutant left: the seal
  before inserting (a group begun with no merge never joins the typing before it). The pty driver's `insertdate`
  mode inserts the date twice and undoes once (not the time, whose seconds differ between the runs).
- Read block/write block (Python's `65e967209`): ^K R and ^K W (nav's `ReadBlock`, `WriteBlock`; Editor > Edit >
  *Paste from...* / *Copy to...*) are bound in the editor's ^K table and handled by the **`EditWindow`**, which
  spawns `edit_window::read_block`/`write_block` and enables WriteBlock only with a block. Both ask for a name in
  Shift+F4's `EditFileDialog`, retitled, its field's history `"blockfile"` (`block_file`), joined after
  `filecopy::expand_user` to the edited file's directory (the working directory for an unnamed text).
  `FileEditor::block_file_text` is **text, not a string** (a stream block with its own breaks, a column block's
  lines unpadded joined by the file's break), so an undecodable byte is written back as read; `write_block` reads it
  before asking, refuses a directory, asks *File X already exists. Overwrite?* (yes-no, only Yes writes), writes
  with `editor::save::write_file` and raises `FileSaved`. `FileEditor::read_block` inserts the decoded file in the
  file's breaks (replacing the block with *Persistent blocks* off), marks it unless under column blocks or empty, the
  cursor at its start. The tests' `marked_in(root, ..)` keeps the fixture for the written file. **Two runs in one test
  share the thread's database**, so the second reopens the file where the edit history left it (cursor, vertical
  blocks): press Home first, or split the test. Tests beyond Python's (mutations showed them uncaught): a directory, a
  short line's padding left out, the panel re-read, `~`, the history id, Esc on the question, a read marking nothing
  under column blocks or for an empty file, a read replacing the block. Equivalent mutant left: the seal before
  reading (a group begun with no merge never joins typing). The pty driver's `blockfile` mode writes, is asked about
  overwriting, reads `two.py` in, and removes `part.txt` after each side.
- File dialog (Python's `d6ddd96b5`, the second "Read block/write block"): **navml's `dialog/file_dialog/`** --
  markup+Rust `FileDialog(Dialog)` (DN's `TFileDialog`, 47x19; `insert_with(tree, frame, FileDialogSetup)` for
  Python's keywords -- title, label, history id, directory, wildcard, hidden -- answering the full path as a `String`;
  `file_name` normalises by hand, `valid` lists a wildcard or a directory and stays up or says `INVALID_DIRECTORY`/
  `INVALID_FILE_NAME` with the keyboard back on the line, `record_history` keeps the full path and `Dialog`'s own
  recording never runs) -- and Rust-only **`dialog/file_list/`**: `FileList` (a `ListViewer` embedder, `ChosenEvent`
  with the `FileItem` as data, the typed prefix search with its caret), member `FileInfoPane` (path and focused
  entry, `DATE_FORMAT` through navml's new `datetime::local_time`), `scan`, `absolute`, `normalize`. **A list is out
  of the tree while its own Enter runs**, so the dialog writes both lists through `FileList::cells()`, a `Copy`
  `ListCells`. Left/Right between controls are a `KeyEvent` handler over `Modal`'s that calls
  `Modal::shortcut_key`, as `AttrDialog`'s Up/Down; Tab skips an empty *Files* list in `focus_order`; the caption's
  link to the line is set by the hand-written half. **`fnmatch` moved down** from nav's `filetypes` to
  `navml::fnmatch::fnmatch_case`, which both use. nav: the editor's block commands are renamed after DN's `cm*`
  (`Clear`, `BlockStart`, `BlockEnd`, `UpcaseBlock`, `LowcaseBlock`, `MoveBlockStart`, `MoveBlockEnd`, `BlockRead`,
  `BlockWrite`); ^K R/^K W ask through the file dialog (*Paste from File* / *Copy block to*, history
  `BLOCK_FILE_HISTORY` `"edit_paste_from"`, the active manager's active panel listed first, else the file's
  directory, dot-files as *Show hidden files* says); `block_file_text` joins lines with the *Line divisor*
  (`file_editor::line_divisor`, shared with `open`) and never pads; `read_block` turns column blocks off and marks
  what it read; `write_block` asks *Yes*/*A~p~pend*/*Cancel* (the `no` button recaptioned), then *Modify it anyway?*
  for a file the user may not write (`fileerase::writable`, now `pub(crate)`), making it writable and putting its
  mode back. The sheet's `FileInfoPane` rule; sheet byte for byte Python's. Tests: navml's `tests/test_file_dialog.rs`
  (a `Step` is an action or a look at the dialog while up); `file_dialog` joins the markup-halves lists in
  `test_navml.rs` and navml-build's `test_nml_build.rs`. Tests beyond Python's (mutations showed them uncaught): a
  bracket alone is a wildcard, `..` before a name sorting under it, a wildcard in a vanished directory, a directory's
  `name/*` and *Directory*, the pane with no files matching, the search's case folding and fresh start; nav's active
  panel listed, an unpadded short line, the panel re-read, Esc and Cancel on the questions, `~`, an empty file, the
  block replaced, a rectangle unmarked by ^K R. Equivalent mutants left: the empty-line guard on a wildcard (an empty
  line names the listed directory), the name line's guard on Left/Right (the line takes both itself), `scan`'s
  `absolute` (the dialog passes an absolute path). The pty driver's `filedialog` mode writes, appends, and reads
  `two.py` found by a search in the Files list.
- Markers (Python's `00cf41e80`): ^K1..^K9 and ^Q1..^Q9 are DN's `cmPlaceMarker`/`cmGotoMarker` (nav's tuple
  structs `PlaceMarker(n)`/`GotoMarker(n)`, default 1, in the editor's `wordstar!` tables as bare digits).
  `FileEditor::markers` is an `Rc<Cell<Markers>>` (`[Option<(line, col)>; MARKERS]`, fixed places an edit does not
  move, cleared by `open`); `place_marker`, `goto_marker` (a movement without Shift, so `command` treats it as one
  for *Persistent blocks*; the cursor centred both ways), `markers_text`/`restore_markers` (`line:col` nine times,
  comma-separated; anything but plain digits unset). `EditRecord` gained `marks: String`, written by
  `remember_history` and read back by `recall_history` whatever *Store editor position* says. Tests beyond Python's
  (mutations showed them uncaught): the sideways centring, the typing run ended, unmarking without persistent
  blocks, a signed number unreadable. Equivalent mutants left: `goto_marker`'s `.min(last)` (the line is never past
  the last) and `open`'s reset (an editor is opened once). The pty driver's `markers` mode places, goes to an unset
  and a set marker, and gets it back from the history.
- Calc block, sort block (Python's `ecbf34fad`): nav's `SortBlock` (^K S, Alt+T) and `CalcBlock` (Alt+Ins; ^K U
  stays Unindent), on Editor > Block's *Sort* and *Calculate sum*; `VerticalBlocks` is now **`SwitchBlock`**
  (^B V too, a `wordstar!("ctrl+b")` chord). **^K H / Alt+H hide the block** rather than unmark it:
  `FileEditor::block_hidden` (`not BlockVisible`), `marked()` (shown or hidden) beside `has_block()` (marked and
  shown, what `enables` asks; HideBlock asks `marked`), reset by `unmark`, `set_block`, `set_ordered` and
  `read_block`, and nothing painted while hidden (`block_columns`; `painted_columns` for the tests). `SwitchBlock`
  keeps the block and reads it the other way (stream ends <-> rectangle corners), dropping one that would enclose
  nothing. Sort (stable, code points, each place keeping its ending, one undo) and Calculate (the sum to the
  clipboard) refuse a stream block with *Vertical blocks need for this operation* (`FileEditor::VERTICAL_NEEDED`,
  an Error box spawned through `Tree::waker()`); both run from `column_command`, which has the tree.
  **`block_sum` adds as Python's `Decimal`** with no allowed crate for it: a hand-written `Exact` (digits and an
  exponent; `_NUMBER`'s grammar, ASCII digits only), exact addition rounded half to even at 28 digits, printed as
  `format(.., "f")` with the trailing zeros cut; checked against Python on 4000 random sums. Known differences: a
  Unicode digit (Python's `\d`) is not a number here, and a piece whose exponent is past Python's +-999999 counts as
  nothing where Python raises. Tests beyond Python's (mutations showed them uncaught): rounding, a dangling
  exponent and a second point; every way of marking showing a hidden block; the commands' enabling; switching
  dropping an empty block (and its hidden flag); sorting sorted lines leaving the text unmodified; a stable sort of
  sixty lines. `unmarking_drops_a_half_made_mark` now unmarks by a movement without *Persistent blocks*. Equivalent
  mutants left: the clamps of a rectangle to the last line (a rectangle never lies past it), `index_at`'s `min`
  (its index never passes the line), and the carry's dropped nought (the value prints the same). The pty driver's
  `sortcalc` mode sorts, sums and pastes, hides and shows, in a new file.
- Print (Python's `a13a1f016`): nav's **`crate::printing`** hands a job to the system's spooler, `lp` or else
  `lpr` (`print_command`, `NO_SPOOLER`, `TIMEOUT` 10 s; Python's `subprocess.run` by hand: stdin fed and stderr
  drained on threads, polled to the deadline, killed past it). A **`Spooler`** is made on the loop's thread, which
  is where a test's stand-in is read (`printing::hooks::SPOOLER`: a `Which` and a `Run`, both `Arc` closures,
  Python's monkeypatched `shutil.which` and `subprocess.run`), then runs off the loop with
  `Spooler::run_off_loop` (a `std::thread` and a oneshot, Python's `run_in_executor`); `spool(data)` and
  `spool_file(path)` (the name made absolute, so it is never an option) answer None or why not -- stderr trimmed,
  else `lp failed (N)`. **`PrintFile` is now the application's command** (`crate::commands`; re-exported from
  `widgets/manager/commands.rs` for Ctrl+F9's `keys:` line), answered by whichever window has it. The editor: nav's
  `PrintBlock` (^K P; Shift+F8 in `EditWindow`'s `keys:`, F8 `PrintFile`; File > Print / Print block),
  `FileEditor::block_lines` (DN's `GetSelection`: a stream block split at its breaks, a column block's columns
  unpadded; `block_file_text` joins them with the divisor, and the old private range is `block_line_range`) and
  `text_lines`; `edit_window::print` asks *Print N line(s)?* under *Confirmation* (the window's `ask` now takes a
  title) and sends the lines LF-ended, an escaped byte as it was, or says *Cannot print: ...*; a text ending in a
  break prints no empty line after it. The `Manager`: `PrintFile` enabled as Copy is, `manager::print_files(waker,
  panel, entries, here)` -- directories passed over (none left, nothing asked), *Print file NAME?* / *Print N
  files?* counting the whole selection, each file untagged once queued, a refusal saying *Cannot print NAME: ...*
  and stopping. Tests: `navigator/src/tests/print_file.rs` (Python's `test_print_file.py`, whose `spooler()` the
  editor's tests share) and `printing.rs`'s own. Tests beyond Python's (mutations showed them uncaught): the real
  runner on `sh`, a refusal's message or status, a relative name made absolute, the question counting a directory
  that is not printed, Ctrl+F9 waiting for a selection, the run not going on after a refusal is put away, an empty
  text printing its one line. Equivalent mutant left: `print_lines`' empty guard (Shift+F8 needs a shown block, and
  a text always has a line). The pty driver's `print` mode answers every question No, since this machine has a
  real `lp`.
- Jump to bracket pair (Python's `d144006e0`): nav's `BracketPair` (Alt+Left, Alt+Right, ^Q [ -- no Ctrl form,
  as DN's table -- and `"ctrl+q ctrl+]"` pushed after the `wordstar!` table, navkit already reading legacy 0x1D as
  `ctrl+]`). `FileEditor::bracket_pair` (`BRACKETS`, DN's `SearchFwd`/`SearchBwd`: an opener looks forward and a
  closer back, line after line, counting only its own kind, strings and comments not told apart); the command seals
  the typing run and goes there, and is no Shift movement. Tests beyond Python's (mutations showed them uncaught): a
  pair on another line's first or last column, the typing run ended. Equivalent mutant left: the `past > 0` half of
  the guard (`index_at` answers the line's end whenever the cursor is past it). The pty driver's `brackets` mode
  jumps both ways with each key in a new file.
- Clicking the block indicator (Python's `9cb27b5a4`): the edit window's info line is nav's Rust-only **`InfoLine`**
  (`widgets/editor/file_editor/`, beside `FileEditor`, as Python's module holds both; embeds `StaticText`, `Deref`s
  to it so markup sets `text`, type names `InfoLine` then `StaticText`'s), DN's `TInfoLine`: a left press on the
  `(↔)`/`(↕)` indicator emits `SwitchBlock` from the editor, and every press on the line is claimed so it never
  reaches the frame. `FileEditor::block_indicator` is where the indicator stands in `info_text`, in characters, end
  exclusive (the first `(`: nothing before it is one). Python finds the editor as its parent's `editor`; here its
  plain field **`file_editor`** is set by `EditWindow`'s hand-written build -- markup assigns only literals to a plain
  field, and inside the `InfoLine:` block `editor` would name the field, not the window's child. Tests beyond
  Python's (mutations showed them uncaught): a right click, and the column after the indicator while a chord is
  pending (` ^K` follows it). The pty driver's `indicator` mode clicks beside it and twice on it.
- Go to line dialog (Python's `15eb53111`): **Alt+G is DN's `cmGotoLineNumber`** (nav's `GotoLineNumber` "Go to
  line", bound in the editor's table, handled by the `EditWindow`; Editor > Search > *Go to line number...*), and a
  left press on the info line's `line:column` raises it too (`FileEditor::place_indicator`: from the fourth character
  to the first space, `TInfoLine`'s `2 < X < Length(S)`). Markup+Rust **`GotoLineDialog(Dialog)`**
  (`widgets/editor/goto_line_dialog/`, DN's `dlgGotoLine`, 34x8, history `"goto_line"`) opens on what was typed last
  (the thread-local `goto_line_dialog::LAST`, Python's module `_last`), selected; OK answers the line as
  `Answer::of(u64)`, or a cancel for 0, less or nonsense. **`line_number` reads Python's `int` by hand** (a sign,
  digits with single underscores between, saturating past `u64` where Python's integer is unbounded; a Unicode digit
  is not one here). `edit_window::goto_line` runs `FileEditor::go_to_line` (seals the typing run, keeps the column,
  clamps to the last line). Tests beyond Python's (mutations showed them uncaught): the number reader, the place's
  edges and the code beside it, the typing run ended, the text remembered and selected. The pty driver's `gotoline`
  mode goes to a line, reopens, types nonsense, and clicks the place.
- ASCII chart (Python's `29829c050`): **Ctrl+P in the editor is DN's `cmASCIITable`** (nav's `AsciiTable` "Character
  table", in the editor's table, handled by the `EditWindow`; Editor > Misc > *Character table*), and a left press on
  the info line's `[nnn]` raises it too (`FileEditor::code_indicator`: a space after the place to the `]`, DN's
  `cmSpecChar`). Rust-only **`CharTable`** (`widgets/shell/char_table/`, DN's `TTable`: `code: Reactive<i32>`, 32x8
  of `cp437` glyphs through `glyph`, the caret on the code -- the sheet's `CharTable` rule says `block` --, arrows,
  Home/End, a press or drag moves it and focuses, a left double click emits navml's `ChosenEvent`, its node carrying
  the code) and markup+Rust **`AsciiChart(Dialog)`** (`widgets/shell/ascii_chart/`, `TASCIIChart`, 34x12, the
  dialog's row and message hidden, the report `  Char: c Decimal: nnn Hex: hh` from an effect registered in
  `mounted`). Its keys are an instance `KeyEvent` handler over `Modal`'s (calling `Modal::shortcut_key` itself):
  Enter, Ctrl+B and Ctrl+P take the code, any printable character with a code-page-437 code (`code_of`) is taken at
  once, others are swallowed; with the buttons hidden `Default` is disabled, so Enter reaches it. OK answers
  `Answer::of(u8)`; the code last taken is the thread-local `ascii_chart::LAST` (Python's module `_last`, `p` to
  start). `edit_window::ascii_table` types the glyph, a NUL for 0. Python's `test_ascii_chart.py` is
  `navigator/src/tests/ascii_chart.rs` (the chart run through `Dialog::execute` in a Navigator; a double click is
  two posted presses); `CharTable` has unit tests of its own. Tests beyond Python's (mutations showed them
  uncaught): the grid's edges, the caret, the mouse (press, drag, release, another button, a right double click),
  the blank past the grid, Ctrl+B and Ctrl+P, the hidden row and message, NUL for 0; the place test's click on the
  code now expects the chart. Equivalent mutants left: `code_of`'s ASCII fast path and its search starting at 1 (a
  printable ASCII character is its own glyph, and the space is caught first), the swallowing `return true` (nothing
  under the chart takes a plain letter), and focusing the editor after the chart (the desktop gives it back). The pty
  driver's `asciichart` mode picks, types, and clicks the code.
- AsciiTable (Python's `7b3476eaa`): **`AsciiTable` is now the application's command** (`crate::commands`,
  re-exported from `widgets/editor/commands.rs` for the editor's table and menu, as `PrintFile` is), bound to **Ctrl+B
  in the application's table** (Utilities > *Character table*) and answered by whichever is nearer the keyboard: the
  `EditWindow` types into the editor, else the `Shell` puts the glyph on the command line (`shell::ascii_table`,
  nothing for code 0; DN put it back as a key press). The `Shell` disables it while a program has the keys or under
  *Hide command line*. An editor's `^B V` chord keeps Ctrl+B: `Tree::chord_key` asks the focus path's tables before
  the application's, so nothing new was needed. Python's five tests are `navigator/src/tests/ascii_chart.rs`'s (the
  menu entry run with `Tree::emit_soon` from the origin); one beyond Python's (a mutation showed it uncaught): a box
  character goes on the line as Unicode. The pty driver's `asciiline` mode picks `q`, nothing, and `x`.
- Shift+F2 Save as (Python's `dab8aa63b`): the edit window's **F3 is DN's `cmLoadText`** and **Shift+F2 its
  `cmSaveTextAs`** (nav's `LoadText` "Open", `SaveTextAs` "Save as"; Editor > File > *Open...* / *Save as...*), handled
  by the `EditWindow` as tasks. `edit_window::ask_file(waker, editor, title, label, history_id, ok_text)` is the file
  dialog the block commands' `block_file` now calls, and navml's `FileDialogSetup` gained `ok_text` (`fdOpenButton`:
  the OK button recaptioned). `check_for_over(waker, path, append)` is `CheckForOver`, split out of `write_block`:
  with `append` Yes/*Append*/Cancel, without it Yes/Cancel (a `yes-no` box, its No captioned *Cancel*), and the
  read-only *Modify it anyway?* in both, answering `(append, mode to put back)`. `load_text` asks *File X was
  modified. Save?* first (Cancel keeps everything, Yes saves through `save`), opens *Open a File* (`edit_open`,
  *~O~pen*), keeps the left file's record, opens the new one and recalls its record; a file that will not open is
  said and the text stays (a departure, as Python's). `save_as` (*Save File As*, `edit_save`) saves under the new name
  -- the old one back if the write fails -- retitles the window and raises `FileSaved`. Tests beyond Python's
  (mutations showed them uncaught): Cancel on the question, a read-only file's mode put back, a failed write keeping
  the old name, the panel re-read, Yes saving before another opens, the left file coming back where it was left.
  Equivalent mutant left: focusing the editor after F3 (the desktop gives it back as the dialog closes). The pty
  driver's `openas` mode saves as, is asked about overwriting, and opens `two.py`; `copy.txt` is removed after each.
- Ctrl+F2 Save all (Python's `4eb3b46da`): nav's `SaveAll` "Save all" (Ctrl+F2 in `EditWindow`'s `keys:`, so an
  editor's Ctrl+F2 is not the application's HideRight; Editor > File > *Save all...*), handled by the `EditWindow`:
  its handler lists the editors -- its own first (the window is lifted, so `Desktop::windows` cannot find it), then
  every other `EditWindow` front to back -- and spawns `edit_window::save_all`, which saves each one that is modified
  as F2 does, a failure said and the rest going on. A departure, as Python's: an unchanged text is not rewritten.
  One test beyond Python's (a mutation showed it uncaught): the failures said front to back (read-only files in
  read-only directories, since the save renames a temporary over a read-only file). Equivalent mutant left: the
  filter leaving the running window out (it is lifted, so `tree.get` finds no `EditWindow` there). The pty driver's
  `saveall` mode saves `one.txt` with Ctrl+F2, closes unasked, `cat`s it and puts the fixture back.
- SmartPad (Python's `3d681d014`): **Alt+Q is DN's notepad** (`OpenSmartpad` "SmartPad" in `crate::commands`, the
  application's table, ≡ > *SmartPad (TM)*), handled by the `Shell` (and disabled with the rest while a program has
  the keys). nav's **`crate::smartpad`**: `stamp_text()` (`InsertInfo`'s `──────< date time >` and 36 rules, through
  navml's `datetime` clock, which a test pins with `set_clock`) and `open_smartpad(tree, desktop)` -- the open pad
  activated, else a new `EditWindow::insert_with(.., new = true, smartpad = true)` on `settings::smartpad_path()`
  (`SMARTPAD_NAME` `SmartPad.DN` in `$SMARTPAD`'s directory, `~` expanded, else the state directory; the thread-local
  `settings::hooks::SMARTPAD` stands in for the variable, which the parallel tests would share) located two cells in
  from the desktop's edges -- stamped either way, then the console put away. The window's flag is an
  `Arc<AtomicBool>` (`EditWindow::is_smartpad`), since the close question's closure must be `Send`:
  `EditWindow::title_for` gives *SmartPad(TM) - * (title, Window > List, F3 and Save as), `remember_history` keeps
  nothing, `save` raises no `FileSaved`, and closing saves unasked. `FileEditor::stamp(line)` puts the line after the
  text's end (a break first if the last line has text), an empty line under it, the cursor there on the bottom row,
  and leaves an unchanged text unchanged. A departure: a pad that will not open is said (*Cannot open ...*), where
  Python's handler raises. Tests: `navigator/src/tests/smartpad.rs` (Python's `test_smartpad.py`); beyond Python's
  (mutations showed them uncaught): a last line without a break, a changed pad staying changed, the stamp on the
  bottom row after scrolling, no panel re-read, the window list's name, the console put away by a second Alt+Q, the
  variable's `~`. Equivalent mutants left: the seal before stamping (a group begun with no merge never joins
  typing), the second `bump` (`modified` is lazy, and `end` already bumped), `refit`, `flush_effects` and the size's
  `max(1)` (`locate` raises it to the minimum, and the loop lays it out). The pty driver gained a `smartpad` option
  (a shared `SMARTPAD` directory, removed after each side); its `smartpad` mode notes, re-stamps and leaves the
  console, the screens differing only in the stamps' time.
- Find Replace (Python's `7894f3a6a`): **F7 / Ctrl+F7 are DN's `cmFind`/`cmReplace`, Shift+F7 `cmSearchAgain`** and
  Alt+F7 the search again reversed (nav's `StartSearch` "Search", `Replace`, `ContSearch` "Cont. Search",
  `ReverseSearch` "Rev. Search", in `EditWindow`'s `keys:` and Editor > Search; ^Q F, ^Q A and ^Q R in the editor's
  ^Q table). nav's **`crate::editor::search`** is the model: `SearchData` (text, `new` -- None for a plain find --,
  case, whole words, prompt, backward, selected text, from the cursor), the thread's last search
  (`search_data`/`set_search_data`, Python's module record), `find_in_line` and `find(lines, at, data, backward,
  bounds)`, where `bounds` (`search::Bounds`) gives each line's part of the block for *Selected text*; `BREAK_CHARS`
  and `is_break` moved there from the editor. Python compiles a regex; here it is matched by hand, a character
  folded as `re.IGNORECASE` folds it (its single-character lower case, an escaped byte as it is), a whole word
  needing a break or the line's edge at both ends. `FileEditor` gained `word_at_cursor` (the dialog's first
  guess), `find`, `show_found` (the cursor after the match, before it backward), the lit match (`found`, kept with
  the cursor and revision that found it: `found_on_display` answers only while they are unchanged, and
  `found_columns` paints it in the `selected` part when no block is), `replace_found` (its own undo group),
  `go_to`, `place`, `text_end`. Markup+Rust **`FindDialog(Dialog)`** (`widgets/editor/find_dialog/`, `property
  replace`; text and *New text* share history `"find_text"`; the four clusters seeded from the last search;
  `insert_with(tree, frame, word, replace)`; OK answers `FindChoice::Ok`, *Change all* `FindChoice::All`, both
  writing the record back) and **`ReplaceQuery(Dialog)`** (*Replace this occurence?*: Yes, All, No, Cancel;
  `ReplaceChoice`). `edit_window::start_search` and `search` are tasks; **every step that asks nothing runs in one
  `Waker::ask` on the loop** (`steps_from`), as Python's runs without a pause, leaving the loop only for the
  question; *All* stops asking and the count says *N replaces made*, nothing found *Search string not found*. With
  the last match still lit, a search the other way starts from its far side. Tests beyond Python's (mutations
  showed them uncaught): a whole word's break after as well as before, a stop past the line searched backward, the
  last line passed backward, the dialog empty on a blank, a column block's columns (and a rectangle holding no
  match though its lines do), a stream block's partial first and last lines, the typing run ended, a moved cursor,
  the match unlit by a move and painted, OK in Replace asking no more, *Selected text* with no block, All counting
  the one it answered, a cursor past the end put back, one unasked replacement without *Change all*, No passing a
  match by, *From cursor*, the history, the dialogs reopening as the last search left them. The pty driver's
  `findreplace` mode finds, finds no more, replaces with Yes and searches backward in `one.txt`, then abandons it.
- Paragraph formatting (Python's `75b5daebf`): **Alt+J/R/L/C and ^B J/R/L/C are DN's `cmFJustify`/`cmFRight`/
  `cmFLeft`/`cmFCenter`** (nav's `FJustify` "Justify", `FRight`, `FLeft`, `FCenter`, in the editor's own table,
  enabled only with a shown stream block; Editor > Paragraph) and **`SetMargins`** "Margins" (Editor > Paragraph >
  *Margins...*, handled by the `EditWindow`). nav's **`crate::editor::paragraph`** is the model: `Format` for
  Python's mode strings, `words`, `format_lines(lines, format, left, right, indent)` (`FormatBlock` over `Text`, so
  an escaped byte keeps its place in a word; lengths in characters, as Python's `len`) and `fix_margins`
  (`SetFormat`'s corrections). `FileEditor::margins` (an `Rc<Cell<..>>`, seeded at `new` from Editor's
  `left_margin`, `right_margin` and `paragraph`, now honoured) and `format_block`: the block's whole lines -- a
  block ending at a line's start leaves that line out -- in one undo group, joined by the text's own line break;
  the block then covers the new lines (none if no word was left) and the cursor is at its start. Markup+Rust
  **`MarginsDialog(Dialog)`** (`widgets/editor/margins_dialog/`, *Format Margins*, 39x11, its own OK/Cancel/Help, the
  dialog's row and message hidden; `insert_with(tree, frame, margins)`, the left line selected; OK answers
  `Answer::of(Margins)`, each line read as Python's `int` by hand -- `integer`, saturating where Python's has no
  end -- or kept, then `fix_margins`d). Python's overridden `accept` is a closure the OK handler calls: with the
  row hidden, `Dialog::set_accept` would never be asked. `edit_window::set_margins` is a task. Tests beyond Python's
  (mutations showed them uncaught): a one-word line justified, a word too long for its room, a negative indent, a
  block ending inside a line, CR+LF kept, a block of blanks leaving no block, a last line without a break, every
  key and chord, a hidden block (refused by `enables` and by `format_block`, each guard tested apart), the margins
  put right and a sign read, the dialog's seeding and selection. Equivalent mutants left: `joiner` always 1 (it
  only changes the first line's room when one word fills it, and a one-word line is never widened),
  `format_block`'s hidden guard (`enables` refuses first), `last` without `end.line > start.line` (that needs an
  empty block, which is never kept), and the `moved()` before the edit (a group begun with no merge never joins
  typing). The search tests' `searched` pauses three times more before looking: under a loaded machine a search's
  task did not always finish in one. The pty driver's `paragraph` mode justifies, right-aligns, centres and
  left-aligns a typed paragraph in a new file, with *Format Margins* from the menu between.
- Paragraph autowrap (Python's `45baf49e4`): Editor's **`autowrap`** and **`justify_on_wrap`** are honoured, each
  editor seeding its own `FileEditor::autowrap`/`justify_on_wrap` (`Reactive<bool>`) from them, switched and
  ticked by Editor > Options > *Auto wrap* and *Justify on wrap* (nav's `SwitchSave` and `SwitchWrap`, DN's
  `cmSwitchSave`/`cmSwitchWrap` names; handled and checked by the editor). `paragraph::wrap_line(text, cursor,
  left, right, justify)` is `SplitString` (`WRAP_BREAKS`: a blank or `,:.?!+;`; trailing blanks first; a line with
  no break before the margin, or blanks alone before it, cut at the margin -- Python's departure; with `justify`
  the line kept widened by `justify_to`, `AutoJustify`, keeping its indent) answering a `Wrapped` (both lines and
  the cursor's place). `FileEditor::type_text` wraps after the typing's own group when the cursor's column was at
  or past the right margin, in one undo group of its own (`wrap`), the new line joined by the text's own break.
  **Known difference**: a negative right margin, which only a hand-edited file can give, cuts at the line's start,
  where Python's slices count back from its end. Tests beyond Python's (mutations showed them uncaught): every
  break character, a line exactly at the margin, blanks alone before the break, blanks dropped after the cut, a
  cursor in the trailing blanks and at the end of what stays, an indent kept by justify, the negative margin;
  typing before the margin, inside a word past it, CR+LF kept, and a tab line whose cursor stays on its line.
  Equivalent mutants left: the cursor's `>= tail_start` as `>` (the next branch answers the same place),
  `justify_to`'s one-word guard (`justify` leaves one part alone), and the `moved()` before the wrap (a group
  begun with no merge never joins typing). The pty driver's `autowrap` mode types past the margin twice, undoes a
  wrap and switches *Auto wrap* off from the menu.
- Autobrackets (Python's `9182bb0e0`): Editor's **`auto_brackets`** is honoured, each editor seeding its own
  `FileEditor::auto_brackets` (`Reactive<bool>`), switched and ticked by Editor > Options > *AutoBrackets* (nav's
  `SwitchBrackets`, DN's `cmSwitchBrackets`). `FileEditor::type_text` asks `closing_pair` (named apart from the
  Alt+Left/Right `bracket_pair`): `(`, `{` or `[` typed in insert mode at a line's end or before a blank goes in
  with its partner, the cursor between, so one in front of a word or before its own partner stays single. Tests
  beyond Python's (mutations showed them uncaught): overwrite at a line's end, `{` paired, a second switch turning
  it off. Equivalent mutant left: the `past > 0` half of the test (a cursor past the end has the line's length as
  its index). The pty driver's `autobrackets` mode pairs, stays single before a word and switches it off from the
  menu.
- Indents (Python's `b3c199afa`): **Enter and Backspace are DN's `MakeEnter` and `MakeBack`**, and Editor >
  Options > *Autoindent* and *Backspace indents* switch them per editor (nav's `SwitchIndent`, `SwitchBack`;
  `FileEditor::auto_indent`/`back_indent`, `Reactive<bool>` seeded from `auto_indent` and `backspace_unindents`,
  handled and ticked by the editor). `new_line`: in overwrite no split -- the cursor to the next line's start, a
  line added past the last; inserting, the kept part loses its trailing spaces and the moved part the line's last
  ones (spaces only, a tab stays); with *Autoindent* the moved part's leading blanks give way to the kept part's
  indent (the whole line's, if that part is blank) and the cursor goes there, without it the part moves as it is
  and the cursor to column 0; a new line with nothing after its indent stays empty. `unindent`: only on a line's
  first character or anywhere on an all-blank line, never inside a tab or on the first line; the nearest line
  above with text and a narrower indent says how far, the blanks before the cursor becoming that many spaces (a
  blank line emptied, the cursor waiting there); no such line, the plain Backspace. So the earlier
  `unindenting_where_nothing_goes_leaves_the_text_unmodified` became `unindenting_a_blank_line_empties_it_..`.
  Tests beyond Python's (mutations showed them uncaught): a tab kept before the cursor, a moved part of a tab
  alone, the indented line's end, Backspace inside a blank line's tab, a second switch. Equivalent mutants left:
  `unindent`'s `line == 0` (no line above gives no target), the `past > 0` half (past the end is `index >= len`),
  `target > 0` (no spaces to insert), and the moved part's own trim (it is asked only whether it is empty, and
  the indent's drain empties an all-blank one). The pty driver's `indents` mode splits, indents, unindents and
  overwrites in a new file, ticks both in the menu and turns *Autoindent* off.
- Right-click handling fix (Python's `16295d2c5`): **a window claims every press and double click that reaches
  it**, as a Turbo Vision window was opaque: navml's `Window::on_mouse_click` (after its children declined, unless
  a drag holds it) and `on_double_click` answer true, so a right click nothing inside wants no longer falls through
  to the window behind, which raised it and swapped the two on every click. nav's windows all delegate to it. One
  test beyond Python's (a mutation showed it uncaught): a double click on the front window's body does not zoom
  the window whose title lies under it. The pty driver's `rightclick` mode right-clicks a viewer's frame twice over
  the file manager. Taken alongside, CI's copy and delete tests wait for their worker's box to close
  (`copy_dialog::until_closed`, up to `CLOSE_STEPS` steps) where they had checked a fixed three steps after Enter.
- Buttons arrow navigation (Python's `babf492a7`): **the arrows walk a dialog's buttons** (a departure: `TButton`
  left them alone) -- navml's `Button::on_key` gives Left/Up to the previous and Right/Down to the next of
  `Button::row(id, tree)`, the unbroken run of buttons around it in its nearest modal's (else the root's)
  `Tree::focusable`, hidden and disabled ones already out, and declines at either end or while a Space holds it
  down, so the key goes on outward. The asking button is lifted, so the row is found by its id and `find::<Button>`
  is asked only of the others. Tests beyond Python's (mutations showed them uncaught): a held Space keeps the
  keyboard, and the walk stops before a control after the buttons. Equivalent mutant left: the row of a button
  outside the tab order (it cannot find itself in either). The pty driver's `buttonarrows` mode walks F7's
  buttons.
- Async file operations, phase A (Python's `3a840ab54`): **what the screen waited on is read on a thread**. navkit:
  `glyphs::spinner(name, tier)` (`dos` `▌▀▐▄`, `braille`, ASCII `|/-\` below `GLYPHS_UNICODE`) and the testing
  **`Action::until(pred)`** / `until_within` (Python's `Until`: polled through `Waker::ask` every 5 ms, two seconds,
  then an `io::Error` "Until: still waiting after .."). navml: **`navml::background::Background`** (a named pool,
  `const fn new(name, workers)`; `run(&repeats, work, done(T))` and `run_in(tree, work, done(&mut Tree, T))`,
  inline with no application running). Python hands the answer back with `call_soon_threadsafe`; a widget asking
  while it paints or from an effect holds no tree and its cells cannot cross threads, so **the answer is collected on
  the loop by a repeat that polls a channel** (`background::POLL`, 10 ms) and ends itself, then invalidates the tree.
  The Rust-only **`Spinner`** (`widgets/spinner/`, `FRAMES` keyword property, `frame`/`interval`, a repeat armed from
  `mounted`, cancelled in `unmounting`). `TreeView::offload` (Python's `probe_in_background`: a Rust node is not
  `Send`, so the tree is given what builds the thread's part of a probe) and `node_has_children` (`[+]` until the
  answer is in; `TreeNode::known_children`, `has_probe`); `FileDialog::read_directory(tree, then)` on a pool, a
  `reading` counter dropping an overtaken read, the first read on the spot (`read_now`), `change_to` (now public)
  placing the keyboard in `then`, `listed_files`, and `file_dialog::hooks::BEFORE_SCAN`. nav: **`crate::job::FileJob`**
  (position, total, `cancellable`) and **`FileError`** (`Io`, `Stopped`, `NotEnoughMemory`); **`crate::memory`**
  (`/proc/meminfo`'s `MemAvailable`, else `sysconf`; `EDIT_BUDGET` 0.75; `NOT_ENOUGH_MEMORY`, `out_of_memory`); 
  **`crate::progress`** (`PROGRESS_DELAY`/`PROGRESS_TICK` moved here, `SLOW_PROGRESS_DELAY` 1 s, `close_box`,
  **`run_with_progress(waker, work, stop, make_box, delay)`**: the work on a `std::thread`, the box after `delay`, a
  guard that stops the job if the task is dropped -- so quitting during a viewer search stops its thread). The
  editor: `document::LineReader` (a CR at a chunk's end waits for the next), `read_document(path, job, chunk,
  budget)` (refuses a non-regular file unopened; the budget checked before and projected after each chunk),
  `read_text`, `encode_lines`; `save::write_chunks` (a stop between chunks removes the temporary; written in place it
  is not `cancellable`); `EditBuffer::save_point`/`mark_saved_at` (a point undone meanwhile saves nothing);
  `FileEditor::use_document`, `snapshot`, `saved`. **`widgets/editor/loading`** (`read_in_background`,
  `load_document`, `write_in_background`, `slow_delay`) under markup+Rust **`WriteWin(Dialog)`**
  (`widgets/file_ops/write_win/`: *Reading file* / *Writing file*, a spinner, a gauge, *Cancel* hidden and Esc
  refused while not cancellable; it reads its job on a repeat, as `SearchProgress` does). `EditWindow` saves one at a
  time (`saving`, an `Arc` tokio mutex) through `write`; F3, ^K R, ^K W and Shift+F2 go through the threads.
  `file_history::open_viewer`/`open_editor` and `smartpad::open_smartpad` are **async** (a second open of the same
  file or pad while the first is read does nothing: `OPENING`), `FileWindow::insert_on`/`EditWindow::insert_on` take
  what was read, `viewer::opener(path)` (the `ViewSource` is `Send` now: `Arc<[u8]>`). **`Panel` reads on a thread**
  (`SCANNER`, four workers): its rescan effect waits `SCAN_GRACE` (50 ms) for the read and shows it in the same frame,
  else sets `scanning` (rows cleared only for a new directory; *Reading directory...*) and a repeat collects it, a
  `generation` dropping a read the panel moved on from, a superseded read handing on its cursor target; with no
  application it waits. `DirectoryTree` counts on `COUNTS` (a blank line until counted, `count_of`) and probes off
  the loop; the quick view opens on `nav-quick` (`QuickViewer::opener`, `QuickOpener::show`, only the file still
  wanted shown); Alt+E's facts are `attr_dialog::gather`/`gatherer` under *Reading file attributes*
  (`AttrDialog::insert_with`, `Facts`); the bookmarks box looks at the mounts and which places exist on a thread
  (`bookmark_menu(.., present)`, `bookmarks::mounted_places_here`). The sheet's `Spinner` rule (byte for byte
  Python's). Test hooks, read on the loop's thread and run on the worker's: `loading::hooks` (`DELAY`, `BEFORE_READ`,
  `BEFORE_WRITE`, the latter run by `save::hooks::BEFORE_FIRST_CHUNK` after the in-place decision, as Python's held
  generator is), `memory::hooks`, `panel::hooks::BEFORE_SCAN`/`SCAN_GRACE`, `directory_tree::hooks`, `viewer::
  slow_openings`, `attr_dialog::hooks::BEFORE_GATHER`. **An `ask` can wait a frame**, so tests that opened, saved or
  reopened a box after a fixed pause now wait for it (`settled()`, `box_shown()`, `file_dialog_up()`, `opened()`,
  `box_up()`, `edit_text` waiting for its window). Tests: `tests/editor_loading.rs`, `background_reads.rs`,
  `panel_scan.rs` (Python's three files), the viewer's quitting test; beyond Python's: the edit budget's three
  quarters, `encode_lines`' progress, a kept save point, a second save waiting for the first, a spinner turning
  only while mounted, the spinner's ASCII and default frames, a second Alt+Q reaching `open_smartpad` past the box
  (the old test's key met the modal), a re-read before a slow read lands keeping where the cursor was going, a
  waiting probe asked once however often the tree paints, an unreadable directory showing no branch, and a count
  a re-read overtook not replacing the new one -- which was a real race: `counting` held the path again for the
  re-read's count, so the stale one landed and the fresh one was dropped; a re-read now bumps the switch's
  `count_generation` and a count landing from an older one is dropped. Equivalent mutants left: `mark_saved_at`'s
  `Lost` (serials are never reused, so an undone group's never equals the top again), the panel's `generation`
  check on a late read (a new read cancels the old repeat, and a cancelled repeat's queued tick is skipped), and
  `TreeView`'s `revision` bump after a probe (the poll invalidates the tree and the branch is read live; no row
  changes). The pty driver's `asyncread` mode opens, saves, views, surveys, toggles the tree and the quick view
  and re-reads, all fast enough that no box shows; the screens differ only in Alt+E's time, the save's own. A
  freshly linked `nav` can miss the first keys on a cold start: run the mode again before blaming the port.
- Spinner braille (Python's `ed8795aea`): navkit's `SPINNERS` gained **`auto`**, now `DEFAULT_SPINNER`: braille at
  `GLYPHS_NERD` (every Nerd Font draws it), the half blocks below, ASCII below `GLYPHS_UNICODE` as before;
  `glyphs::spinner` gives a name it does not know the same answer, and a set asked for by name is kept. `auto`'s
  entry in the table is the half blocks, which `spinner` overrules. Tests beyond Python's (mutations showed them
  uncaught): `auto` and an unknown name at both tiers in navkit's own tests, and a `Spinner` with no `frames`
  declared painting braille only at the Nerd tier. The pty cannot show a spinner (a box comes up only for a read
  past a second), so `asyncread` only checked nothing else moved.
- Draw lines (Python's `cb0bc8968`): **F4 in the editor is DN's `cmSwitchDrawMode`** (nav's `SwitchDrawMode` "Line
  Drawing", in the editor's own table; ^Q M, ^Q ^M and `ctrl+q enter` -- Ctrl+M arriving as Enter -- in its ^Q table;
  Editor > Misc > *Line Drawing*). nav's **`crate::editor::linedraw`** is the model (`drawn([up, right, down, left],
  double, direction, came)`, `without_arm(char, arm)`; DN's four 15-entry tables `Line00/01/10/11` by mask -- up 1,
  right 2, down 4, left 8 -- and the `…Contact` sets). `FileEditor::draw_mode` (`Reactive<u8>`: off, single, double)
  and a private `pen` (`LastDir`, an `Rc<Cell>`, lifted by every switch and changed only by a stroke, so a plain move
  keeps it); the info line's last mark is `block_mark` (`{┼}`/`{╬}`, ASCII `{+}`/`{#}`, where `(↔)`/`(↕)` was), and
  `block_indicator` finds a `{` as well as a `(`. **Python overrides `_run_key`, the step that runs a widget's key
  table**, since a command does not carry the Shift or Ctrl that decide; navkit gained **`Widget::intercept_key`**,
  which `Tree::dispatch_key` offers each widget on the focus path before its table (the widget lifted), declining by
  default. `FileEditor::intercept_key` takes the arrows and Ctrl+E/D/X/S while drawing: Shift draws, Ctrl erases,
  neither moves; Alt and a bare letter are not drawing keys. `draw_line` reads the four neighbours as `char`s (a
  blank past a line's end or outside the text), puts a character with `put` (the line padded with blanks), skips the
  stroke going straight back the way the pen came, erases by blanking the cell and taking the arm into it off any
  neighbouring junction, and adds a line going down off the last; each stroke is one undo group. Tests beyond
  Python's (mutations showed them uncaught): navkit's intercepted key never reaching the table; crossing a line of
  the pen's own weight, going left across the other weight, each neighbour's arm alone, a junction without the arm
  and the mixed tables' junctions; ^Q M, straight back, a plain move keeping the pen, a switch lifting it, Alt and a
  bare letter, Ctrl+X/Ctrl+E, drawing what is there leaving the text unmodified, erasing beside a junction above,
  below and left, the indicator's place, every mark. Equivalent mutants left: `without_arm`'s blank for a mask of
  nought (a junction less one arm keeps two at least), and three guards Python has too -- `cell`'s `past > 0` and
  `col < 0` (past the end the index is the line's length; a column below nought wraps past it), `draw_line`'s width
  check before the right neighbour (past the line's end the cell is a blank, which has no arm) and the left move's
  `max(0)` (`go_column` clamps). The pty driver's `linedraw` mode draws a box, a double line across it, erases,
  undoes and switches off with ^Q^M in a new file.
- Duplicate line (Python's `aee6d1293`): **F6 in the editor is DN's `cmDuplicateLine`** (nav's `DuplicateLine` "Dupe",
  in the editor's own table; Editor > Misc > *Duplicate line*, so the edit window's key bar shows *F6 Dupe*).
  `FileEditor::duplicate_line` puts the file's usual break and a copy of the line after the line's own text, one
  undo group: the line keeps its ending, the cursor stays. Tests beyond Python's (mutations showed them uncaught): a
  CR+LF line in an LF file keeping its ending while the copy takes LF, and the typing run ended. Equivalent mutants
  left: the seal before it (a group begun with no merge never joins typing) and putting the cursor back (an
  insertion after the line's text never moves it). The pty driver's `dupline` mode copies two lines, undoes one and
  opens Editor > Misc.
- Upper/lower/capitalize for the word and the line (Python's `57df4c995`): DN's `cmUpWord`/`cmLowWord`/`cmCapWord`
  and `cmUpString`/`cmLowString`/`cmCapString` (nav's `UpWord` .. `CapString`, titled, in the editor's own table:
  Ctrl+[, Ctrl+], Ctrl+\ and Alt+/ for the word, Ctrl+Shift+[ ] \ for the line; Editor > Misc > Uppercase,
  Lowercase, Capitalize > *Word*/*Line*). `FileEditor::recase_here(change, line)`: nothing on a blank line, the line
  loses its trailing blanks either way, the word runs back from the cursor (clamped to the text) to a `BREAK_CHARS`
  character and on to the next, nothing written when nothing changes, the cursor stays, one undo group; capitalising
  is the block's `capitalized`. Ctrl+[ is Esc's byte, so it and the Ctrl+Shift forms arrive only under the kitty
  protocol. **A kitty Ctrl key kept no Shift**: navkit's `key_event` dropped it for any character with Ctrl, where
  Python's `_kitty_key` keeps it, so `CSI 91;6u` read as Ctrl+[; it now passes crossterm's Shift on (a legacy C0
  byte carries none), tested in `test_input.rs`. Tests beyond Python's (mutations showed them uncaught): the other
  two line keys, a cursor in the trailing blanks, a word already in that case leaving the text unmodified. Equivalent
  mutants left: the seal before it (a group begun with no merge never joins typing) and putting the cursor back (the
  edit never moves it). The pty driver's `casing` mode sends every key as a kitty terminal does (the modifier's
  press, the key, both releases): after one bare modifier Rust reads a legacy byte as a kitty press, which holds its
  modifier with no release to come, and the key bar would show that row.
- Optimal fill (Python's `893d94abb`): Editor's **`optimal_fill`** is honoured, each editor seeding its own
  `FileEditor::optimal_fill` (`Reactive<bool>`), switched and ticked by Editor > Options > *Optimal fill* (nav's
  `SwitchFill`, DN's `cmSwitchFill`). `editor::columns::optimal_fill(line, tab)` is DN's `CompressString`: chunk by
  chunk of `tab` columns, a chunk ending in two blanks or more has that run made one tab; a lone blank and a last
  chunk the line ends inside stay; a tab already there is kept, a wide character counts two. The text keeps its
  blanks: only what is written is filled, through `FileEditor::filled` -- in `snapshot` (so F2, Save as, Save all
  and the SmartPad), `save` (now encoding the snapshot) and `block_file_text` (^K W). Tests beyond Python's
  (mutations showed them uncaught): a lone blank ending a chunk and exactly two, and the editor's own tab size. The
  pty driver's `optfill` mode ticks it from the menu, types, saves and shows the file with `od -c`.
- Highlight the cursor's line and column (Python's `4be40fc05`): Editor's **`highlight_line`** and
  **`highlight_column`** are honoured, each editor seeding its own `FileEditor::highlight_line`/`highlight_column`
  (`Reactive<bool>`), switched and ticked by Editor > Options > *Current line highlight* / *Current column
  highlight* (nav's `SwitchHiLine`, `SwitchHiColumn`, DN's `cmSwitchHiLine`/`cmSwitchHiColumn`). `FileEditor::render`
  paints the cursor's line whole in the `current_line` part (a block or lit match on it in `current_line_selected`)
  and then the cursor's column on every row, text or not, in `current_column`, keeping each cell's character. The
  sheet gained the three rules (DN's `[182]`, `[183]`, `[185]`; byte for byte Python's), the theme variables being
  there already. One test beyond Python's (a mutation showed it uncaught): the default theme gives *Current line
  selected* *Selected*'s colours, so a sheet of the test's own tells a block on the current line apart. The pty
  driver's `highlight` mode presets both, moves, marks on the lit line and switches the line off from the menu.
- Overwrite blocks (Python's `9c4626585`): Editor's **`overwrite_blocks`** is honoured, and the block is taken only
  under DN's `(ebfPbl + ebfObl) = ebfObl` -- *Overwrite blocks* on and *Persistent blocks* off
  (`file_editor::overwrites_blocks`). `begin_replacing` became **`begin_typed`** (typing, a paste and a rectangle
  paste: the block taken in the same undo group under that pair, else `block_off`), **`block_off`** is DN's `BlockOff`
  (with *Persistent blocks* off the block goes, on it stays), and `deleting_block` is Del's alone: the block under the
  pair, else `block_off` and the usual Del. Backspace never takes the block (`BlockOff; MakeBack`), Enter only
  `block_off`s, and Tab, ^Q D/^Q T and ^K R leave the block where it is. So *Persistent blocks* off alone no longer
  replaces anything: the earlier step's tests of that became Python's new ones, and ours (Enter and Tab, the date,
  ^K R) now say the block is never taken. Tests beyond Python's (mutations showed them uncaught): under the pair with
  no block, typing stays one undo run and Del deletes a character. The pty driver's `nopersist` mode now only
  unmarks; its `overblocks` mode presets the pair and replaces, deletes, backspaces, splits and tabs.
- Create backup files (Python's `d7c098f25`): Editor's **`create_backup`** is honoured: F2 (and so Save all and the
  SmartPad's save) keeps the old file as **`NAME.bak`** (`editor::save::backup_of`: `.bak` *after* the name, a
  departure from DN's 8.3 `.BAK` in place of the extension). `write_chunks` gained `backup` and `write_file` a
  `write_file_backed` twin (Python's keyword): the old file is hard-linked to the backup once the new text is all
  written, just before the rename, so a stopped or failed write leaves the old backup alone and the backup keeps
  mode, owner and times; a write in place copies it first (`copy_whole`, `shutil.copy2`: bytes, mode, times); an
  old backup that cannot be removed, or a backup that cannot be made, is no reason not to save. Save as and ^K W
  pass false, as `CheckForOver` never had a file to back up. Tests beyond Python's (mutations showed them
  uncaught): an in-place write makes no backup unasked, and a copied backup keeps the old file's time. Equivalent
  mutants left: the "an old file exists" guard (with none, the link and the copy both fail) and the return after
  an old backup that cannot be removed (the link and the copy then fail on it). The pty driver's `backup` mode saves
  twice, saves as over a file and lists what is left.
- Lock file and Panel sort by (Python's `222f3b5ea`): Editor's **`lock_file`** is honoured (off by default): nav's
  **`crate::editor::lock`** holds an editor's file with an advisory `flock` (`take(path) -> Option<LockKey>`, the
  device and inode; `release`), one descriptor per file shared and counted within the program, in a process-wide
  `Mutex` -- not the thread's, since a save asks it from the writing thread -- so a second window on the file shares
  the lock; `locked_elsewhere` (our own lock answers no) and **`refuse_if_locked`** (`WouldBlock`, *locked by another
  program*), which every write asks first whatever the setting: `save::write_chunks` (so F2, Save as, ^K W) and ^K
  W's append. `FileEditor::lock_file` (let go, then taken if the setting is on; at the end of `use_document`, after
  `save`, after every background write -- written or not, since a rename replaces the locked file -- and after Save
  as's new name) and `unlock_file` (the `EditWindow`'s `unmounting`). Python's tests' fixture that clears the table
  has no counterpart: the table is shared by the parallel tests, so each releases its own. **Alt+B is DN's
  `CM_SortBy`** (nav's `SortBy`, Panel > Sort by): `Manager::choose_sort` opens a `PopupMenu` of `SORT_CAPTIONS`
  centred on the active panel (a departure, as Python's), on its mode; a choice calls `Panel::sort_by(mode)` (panics
  on a mode not in `panel::SORT_MODES`, Python's `ValueError`; a re-read keeping the cursor's entry, nothing for the
  mode it has). `Panel::sort_mode` (`Reactive<String>`, seeded from *New Manager defaults*' `sort_by`) is read by the
  rescan, the two flags `executables_first`/`archives_first` untracked at each read (a `KindsFirst` for Python's
  keywords); **`panel::order_entries`** is `TFilesCollection.Compare` (`..` first; directories first except by
  *Type*, DN's *Group* ranked by `filetypes::GROUPS` with `group_of` split out of `category_of`; names case folded,
  the exact name breaking a tie; size and time largest and newest first, without the flags; *Unsorted* the
  directory's order, without them). `DirEntry::sort_key` is gone, `DirEntry::is_executable` (a regular file with an
  x bit) new. Python's `test_panel_scan.py` change (the scan's new arguments) has no counterpart: the hook's
  signature is unchanged. Tests: `navigator/src/tests/panel_sort.rs` (Python's `test_panel_sort.py`) and the lock
  tests in `tests/editor.rs`; beyond Python's (mutations showed them uncaught): the extension case folded, the exact
  name tie, a directory named like an archive and a non-regular executable not leading, the two flags read from the
  settings, the box opening on the panel's mode, ^K W's append refused, Save as holding the new name. The pty
  driver's `sortby` mode sorts by size, time and the menu's name; its `lock` mode holds `one.txt` with `flock` and
  F2 is refused.
- Swap panels (Python's `e6a86a0a2`): **Ctrl+U is DN's `cmSwapPanels`** (nav's `SwapPanels`, untitled, in
  Manager's `keys:` block; Manager > Swap panels). `Manager::swap_panels` shows a hidden side first, moves the right
  panel to the left one's place in the `panels` row (`Tree::place_child`, which re-lays the row; every other child
  is hidden but a replacement), puts a tree or quick view back before the panel it stands in for, and swaps the
  markup's `left`/`right` ids: each panel goes over whole (directory, cursor, tags, modes, order) and keeps the
  keyboard. Every effect and computed that caught the two ids names a panel, not a side, so none changed; Python's
  swapped `on_execute_file` handlers have no counterpart, since `ExecuteFile` walks up to the `Shell`.
  `Manager::command` now takes `&mut self`. Tests: `navigator/src/tests/swap_panels.rs` (Python's
  `test_swap_panels.py`); beyond Python's (mutations showed them uncaught): the menu entry's command, and a tree
  standing in for the *left* panel going to the right (in front of the right panel the swap already leaves it in
  place). Equivalent mutant left: the `invalidate` after it (the re-layout writes reactive cells). The pty driver's
  `swap` mode swaps with a tag, with the tree, with a side hidden, and from the menu.
- Counting directory length (Python's `b10564d53`): **Alt+G is DN's `cmCountLen`** (nav's `CountLength`, untitled,
  in Manager's `keys:` block; Panel > Count directory length). nav's **`crate::dirlength::count_dir_length(path,
  job)`** is `CountDirLen` (every file beneath, dot-files too, a link counted as itself and never followed, an
  unreadable directory as nothing; the job's position kept at the bytes so far, None once stopped).
  `manager::count_length(waker, panel)` counts the directory at the cursor (`..` standing for the one listed) and
  every tagged one on a thread through `run_with_progress`, under *Counting directory length* (`WriteWin`) after
  `slow_delay`; Esc keeps what was counted. `DirEntry` gained `counted` (DN's `Attr or $80`) and `display_size`
  shows a counted directory's bytes in place of `DIR`. **A row is an `Item`, shared by identity and not `Send`**, so
  the task carries indices and entries and puts a new row in each place, only while the panel still shows the read
  it counted (`Panel::listing`, the rescan's generation) -- where Python changes the entries in place and assigns
  a copy of the list. `dirlength::hooks::BEFORE_COUNT` (run on the worker before each directory) is for tests.
  Tests: `navigator/src/tests/dir_length.rs` (Python's `test_dir_length.py`); beyond Python's (mutations showed them
  uncaught): the box's notice and the bytes so far, Esc leaving the rest uncounted, a re-read during the count
  dropping it, only directories counted (at the cursor and tagged), the menu entry's command. Equivalent mutants
  left: the duplicate check on a tagged directory under the cursor (counted twice, the same bytes) and the name
  check before a row is replaced (every change of rows bumps the listing first). The pty driver's `dirlen` mode
  counts `alpha` and `..`, re-reads, and counts from the menu.
- Compare directories dialog (Python's `a3089f733`): Panel > Compare directories is DN's `cmCompareDir` (nav's
  `CompareDir`, untitled and unbound: Ctrl+C stays the clipboard's, so the menu entry shows no key). nav's
  **`crate::dircompare`**: `CompareRequest` (size, time, attributes, contents, select; `Default` is size and time,
  *Select*), `differing(mine, theirs, request, directories, job)` (directories never compared nor tagged; names
  exact; time to the second, this one no newer; the permission bits alone; contents read by hand as
  `filecmp.cmp(shallow=False)` -- sizes first, then chunks -- an unreadable file never the same; comparing contents
  without the two directories panics, Python's `ValueError`; a stopped job None) and `tagged` (*Select* tags exactly
  what differs, *Unselect* takes it out). Markup+Rust **`CompareDialog(Dialog)`** (`widgets/manager/compare_dialog/`,
  OK answers `Answer::of(CompareRequest)` through `CompareDialog::request(options, mode)`).
  `manager::compare_directories(waker, panel, other)` reads both listings after the dialog, compares on the loop,
  or for contents on a thread under *Comparing files* (`WriteWin`, after `slow_delay`; Esc leaves the tags), and
  sets each panel's tags only if it is still in the directory compared. **Python's overridden
  `Dialog.activate_shortcut`** (its own buttons asked last, so *Compare ~c~ontents* beats *~C~ancel*) is navml's
  **`Modal::shortcuts_last`**, an opt-in list `Modal::activate_shortcut` asks after every other control (in tree
  order), which `Dialog::build` fills with its four buttons -- since a derived dialog's own `KeyEvent` handler calls
  `Modal::shortcut_key` itself, the order has to live where the walk does. `dircompare::hooks::BEFORE_COMPARE` (run
  on the worker before a contents comparison) is for tests. Tests: `navigator/src/tests/compare_dirs.rs` (Python's
  `test_compare_dirs.py`); beyond Python's (mutations showed them uncaught): a file against a directory of its
  name, a stopped comparison, the file-type bits ignored by *attributes*, a panel that moved on during the
  comparison left alone. Equivalent mutants left: the size check before reading (the chunks tell them apart) and
  `fill`'s loop (a regular file reads short only at its end). The pty driver's `compare` mode compares the fixture
  with `alpha` by contents, then unselects, then presses Ctrl+C.
- User menu (Python's `71d868f6b`): **F2 is DN's `ExecUserMenu`** (`UserMenu`, already bound in Manager's `keys:`
  block and on Utilities, now handled by the `Shell`; the golden desktop's *User* left the *Disabled* colour, its key
  bar's styles the only line that moved). nav's **`crate::usermenu`** reads `dn.mnu` (USERMENU.PAS for POSIX):
  `parse(text, path, is_global)` (`>N Caption` nested by depth, `>N` alone a line, `>>N` read as `>N`, the number as
  Python's `int` through `margins_dialog::integer`; lines split as `str.splitlines`), `Entry` (`is_line`, `fkey` for
  `F1 `..`F12 `), `Menu::commands` (`Commands`: lines to the next `>`, `;` and blank dropped, `<Title`/`<=default`
  and an unescaped `%3`..`%9` asking), `Side::of` (`FSplit`: a dot-file and `..` have no extension), `expand(text,
  active, passive, Extra { script, params }, quote)` -- DN's macros `! .! !\ !/ !:` and the passive `$` forms, `!!`,
  `$$`, `%%`, `%0`..`%9`, **matched by hand in one pass** where Python uses a regex, a value quoted with
  `shell_quote` only where it needs it and never the typed words or the literals -- `caption`, `script_text`,
  `local_menu` (the nearest above), `global_menu` (beside `navigator.ini`) and `find_menu(start, global,
  want_global)`, which takes the global path because `config_dir`'s test hook is the loop thread's while the search
  runs on another. **`crate::tempdir`** is DN's `SwpDir`: `temp_root` (System setup's *Temporary directory*, now
  honoured, `~` expanded, else `std::env::temp_dir`; the subshell's rc directory goes there too) and
  `private_dir`/`private_dir_in(root)` (`navigator-<uid>`, 0700, refused unless a directory of this user's alone).
  The `Shell`'s `user_menu(waker, want_global)` task finds and reads the menu on a thread, builds a `SubMenu` (the
  ids noted beside their entries, since the popup discards its menu), centres a `PopupMenu` with the captions'
  F-keys, F2 and F4 as its keys; a caption's F-key chooses its item, F2 changes between the local and the global
  menu, F4 edits the one shown, *File dn.mnu not found* when neither exists. `run_menu_item` asks markup+Rust
  **`MenuParamsDialog(Dialog)`** (`widgets/shell/menu_params_dialog/`, *Menu Parameters*, `property caption`, history
  `"menu_params"`, `insert_with(tree, frame, caption, default)`, OK answering the line as typed; the caption's link
  set by the hand-written half), writes `active.lst`/`passive.lst` (the tagged names, else the cursor's; `-` for a
  hidden passive panel) and `usermenu.sh` in the private directory on a thread, and sources it with
  **`Shell::run_command_typed(.., false)`** (Python's `typed=`), which leaves the command line and its history alone.
  Options > *Global menu definition* / *Local menu definition* are nav's `MenuFileEdit`/`LocalMenuFileEdit`
  (`widgets/shell/commands.rs`), opening the file in an editor (`new`, so saving makes it). navml's **`PopupMenu`
  opens submenus** as a `MenuSession` does: `PopupMenu::boxes` is the stack (`menu_box` stays the first), Enter, Right
  or a release on a `SubMenu` drops its box two columns in and one row under the entry (`drop_box`, Python's
  `_drop`; `choose_in` for a given box), Esc or Left closes the top box, a press in a lower box closes those above
  it, the wheel and the caller's keys act on the top box. Tests: `navigator/src/tests/user_menu.rs` (Python's
  `test_user_menu.py`, `Console::ran` standing for the replaced `run_command`, `settings::hooks::CONFIG_DIR` for
  `XDG_CONFIG_HOME`) and navml's `test_menus.rs` for the popup's submenus; beyond Python's (mutations showed them
  uncaught): `..`'s split, a title's leading blanks, F10..F12 and F13, a captionless item with items under it,
  `walk`, a hidden passive panel's `-`, F2 back from the global menu, the command line and history left alone, the
  popup's Left and Esc closing one box, Right on an item, a press closing a submenu and a release reopening one.
  Equivalent mutants left: the F-key dedup (the answer takes the first match anyway) and putting the console away
  before F4's editor (a window opening does that through `OpenedEvent`). The pty driver gained `mnu` (a local
  `dn.mnu` in the fixture) and `global` keys; its `usermenu` mode runs an item, a submenu's asking item and F5's
  list, each output shown with Ctrl+O, then edits the global menu (the screens differ only where `$$HOME` and the
  editor's title name each side's own HOME).
- Panel Options (Python's `448e61db5`): **Alt+S is DN's `cmPanelSetup`** (`PanelSetup`, already in Manager's `keys:`
  block; Panel > *Setup Panel* now names it), handled by the `Manager`, which spawns `manager::panel_setup(waker,
  panel)` on the active panel. Markup+Rust **`PanelSetupDialog(Dialog)`** (`widgets/manager/panel_setup_dialog/`, DN's
  `dlgPanelSetup`, *Panel Options*, 52x17, laid out as `FMDefaultsDialog` with the file mask where that has the left
  panel's kind, history `"file_mask"`; `insert_for(tree, frame, panel)` seeds it from the panel, `answer(sort,
  display, mask)` turns the three values into what OK answers, `Answer::of((String, Marked, String))`; the mask's
  caption is linked to the line by the hand-written half). `Panel` gained **`display: Reactive<Option<Marked>>`**
  (None while it follows the *New Manager defaults*, read live; Python's `frozenset`) and **`file_mask`** (`*`),
  `shows(option)` (its own boxes, else the defaults' -- a free `shows_in` the rescan's effect shares) and
  `set_options(sort, display, mask)` (one re-read keeping the cursor on its entry; a blank mask is `*`; panics on an
  unknown mode as `sort_by` does). The footer, `row_style` and the rescan's `KindsFirst` ask `shows`; the rescan
  tracks `display` and `file_mask`, so Alt+S re-reads (`RereadDir`). **`filetypes::in_filter(name, mask)`** is DN's
  `InFilter` (blanks dropped, `;`-separated, `-` excludes, the last match decides, none matching is out, `""` and
  `*` let everything through, case counted), and `read_directory` (now `pub(crate)`, taking `mask`) leaves out the
  files it refuses but lists every directory, a link to one included. Python's `test_panel_setup.py` is
  `navigator/src/tests/panel_setup.rs`; beyond Python's (mutations showed them uncaught): blanks inside a pattern and
  a tab after `-`, the panel's own boxes deciding its info line and its highlight both ways, *Executable first*
  alone re-reading, the cursor kept, the dialog opening on a panel's own mask and order. Equivalent mutants left: the
  `*` shortcut and the `filtered` guard (both only spare work), the empty-pattern guard (`""` matches no name) and
  the sort index's fallback (a panel's mode is always one of `SORT_MODES`). The pty driver's `panelsetup` mode picks
  Size, unticks *Files highlight*, masks `*.txt`, and opens the dialog again.
- Make list, Fast rename, Find file (Python's `9d1a53d81`): **a panel can show a *Find:* listing** (DN's
  `TFindDrive`). nav's **`crate::filefind`** is the model: `FindRequest` (mask, text, case, whole words, recursive,
  `SCOPES` `disk`/`directory`/`drives`, `advanced` with `Advanced` dates, sizes and `KINDS`), `parse_time`/
  `parse_size`, a hand-written `TextPattern` (`re.search` over bytes: ASCII case fold, `\w` boundaries, the buffer's
  ends counting as boundaries), `holds_in_chunks` (`CHUNK`, Python's monkeypatched constant a parameter), `roots`,
  `mount_point`, and `search` (depth first, subdirectories sorted, a link never entered, one device unless the scope
  is the directory) filling a `FindJob` (`Deref`s to `Job<(), ()>`; `found`, `found_count`, `directory`).
  `FindListing` (title, origin, entries, `live`, `return_to`) is shared as **`Found`**, an `Rc` equal by identity.
  **`DirEntry` gained `directory`** (a found entry's own; `key()` -- the full path for one, else the name -- and
  `path_in(here)`), so tags, bookmarks, untagging (`Panel::untag`, `untag_paths`) and every join a file operation
  makes go through them; `make_entry`, `entry_at`, `restat_found`. `Panel::found: Reactive<Option<Found>>`: the rescan
  shows a live listing as it is and re-stats a finished one on `SCANNER`, drops one whose origin is not the panel's
  path, and its place key is `(path, listing id)`; `show_found`, `leave_found` (`..`, back to `return_to`),
  `go_to_entry` (Enter), `name_cell`, `reload_at(key)`; the title is the listing's, the footer a found entry's whole
  path. **A plain `reload` leaves a re-read already pending for the same directory alone**, since Alt+F6 asks for one
  on the new name and then raises `FileSaved`, whose re-read reaches the panel first (Python emits first).
  Markup+Rust **`FindFileDialog`** (session state the thread's `find_file_dialog::session()`, *Advanced...* a task
  opening **`AdvancedSearchDialog`** (`Limits`) and ticking *Advanced search*), **`FindProgress`** (*Search*, `fit`,
  `found_text`, reading the job on a repeat), **`MakeListDialog`** (history `"make_list"` else `makelist::DEFAULT_NAME`,
  the action from `"command"`, a blank name a cancel); their `Widget` delegation is **`crate::widgets::dialog_widget!`**,
  the setup group's `setup_dialog!` moved up and renamed. A child id may not repeat a field of the hand-written half
  (`kinds`, `options`): those fields are `kind_bits`, `option_bits`. Rust-only **`FastRenameLine`**
  (`widgets/manager/fast_rename/`, an `InputLine` embedded, run as `Dialog::execute` runs a dialog: `insert_over`,
  `execute` answering `(name, key)`): its rectangle is **bound**, since the `Shell` is a `DockLayout` that arranges
  every child of the root but steps around a bound side; a press off it arrives as navkit's `ClickOutsideEvent`, not
  Python's `on_mouse_click`. **`crate::makelist`**: `templates`, `line` (DN's macros by hand, `shell_quote`d),
  `make_lines`, `STORE_PATHS`/`AUTO_PATHS`. The Manager: `find_file` (the search on a thread; a `Found` cannot cross to
  the loop, so the task names it by id and the loop keeps it in the thread-local `SEARCHES` until it ends;
  `refresh_found` on each tick; *No files found*), `fast_rename` (`rename_unless_taken`, a same-file target allowed;
  the key passed on with `Waker::post`), `make_list` (Select first, *Append* asked, `write_list` on a thread; boxes in
  the thread-local `MAKE_LIST_OPTIONS`), `change_inactive` (Shift+Enter, nav's `ChangeInactive`, through
  `bring_side`), and `enables`: MkDir off in a listing, Shift+Enter only on a found entry, Compare only with neither
  panel a listing. `watch_job` gained `abort` (*Cancel search?*, else `ABORT_OPERATION`) and `tick` (Python's
  `refresh`). The editor's `say`/`ask` are `pub(crate)`. Menus: *Make list file...* and File > *Find...* name their
  commands. `filefind::hooks::BEFORE_SEARCH` slows a search for a test. **Known differences**: a name that is not
  UTF-8 goes into a list file lossily, where Python writes its bytes back. And Python's own: Down ending a rename that
  moves the file lands back on it (the re-read puts the cursor on the new name after the Down), both sides alike.
  Tests: `navigator/src/tests/find_file.rs`, `fast_rename.rs`, `make_list.rs` (Python's three); beyond Python's
  (mutations showed them uncaught): a size of nought, the boundary before a whole word and `_`, the drives deduplicated,
  the mount point, *before*, *less* and each kind, the job's directory, the box's text, *Cancel search?* (on a slowed
  search), Shift+Enter off on `..` and outside a listing, Compare off with the other panel a listing, a blank mask, the
  listing re-read in the panel's order, a panel that moved during the search, a hidden side brought back, the dialog
  reopening as left, *Advanced* and *Clear all*; a dot-file's and the root's macros, autodetermine's three branches, a
  template without macros, the boxes kept, a blank name; an emptied name, Left/Right ending the line, a click away, a
  same-file target, Down with the name unchanged. Equivalent mutants left: `holds`' `+ 1` (a match not yet found
  starts within the last `len - 1` bytes, so the byte before it is kept anyway), the one-device rule and the `seen`
  set (only a bind mount or another file system tells them apart), and the re-read when the search ends (a live
  listing is already in the panel's order). The pty driver's `findfile` mode finds, lays the line, Shift+Enters
  (framed by a bare Shift) and opens Select from Alt+L.
- Calculator (Python's `6916c8f96`): **Ctrl+F6 is DN's calculator** (`CCALC.PAS`, `PAR.PAS`; `Calculator`, already
  in Manager's `keys:` block and on Utilities, now handled by the `Shell`, so the key bar's Ctrl row shows *Calc*
  enabled). nav's **`crate::calculator`** is the model: `Number` (`Int(i128)` or `Float(f64)`, Python's `int |
  float`), `tokens` (Python's regular expression read by hand, its alternatives in order: `$hex`, the exponent form
  with its look-ahead, `.digits`, a digit and letters), `number` (DN's `$FF`, `0FFh`, `0x1F`, `101b`, `0b101`,
  `17o`, a leading `0` octal), a precedence-climbing parser building a `Node` tree evaluated afterwards, so `IF`
  asks only the side it takes and an unknown function is refused only when called (Python's closures), Python's
  precedence departure (`^` tightest, from the right), and the display forms `decimal` (a float's `Display` is
  Python's `Decimal(repr(..))` with `"f"`), `radix` (64-bit two's complement, None past it), `exponent` (Python's
  `.10E`, the exponent signed and two digits at least), `shown`, `COPY_AS`. Python's `math` raises where a float
  would go on: `checked` refuses a NaN or an infinity made from finite operands, so `1/exp(1000)` is an error, not
  0. **Known difference**: Python's whole numbers have no end; here one that would pass `i128` becomes a float, so
  `2^200` shows the float's digits and a bitwise operator refuses it. Markup+Rust **`CalculatorWindow(Window)`**
  (`widgets/shell/calculator_window/`, `dlgCalculator`, 49x15 at 10,5; `property rows: Vec<String>`, five
  `StaticText` rows reading `root.rows[n]`; `keys:` Esc `Cancel`, Enter `Default`, Tab/Shift+Tab `SelectNext`/
  `SelectPrevious`, which it handles: `evaluate` (the line becomes its value, selected, the text into history
  `"calc"`, the keyboard back on the line), `copy_value`, `leave` (history, then `Window::request_close`), `step`
  (Tab wrapping inside the window); the indicator is an effect registered in `mounted`). **Its Alt+letter walk is an
  instance `KeyEvent` handler** set in `build`, as `Modal`'s is: the window is out of the tree while its own `on_key`
  runs, so the click a button's shortcut raises would not reach `on_copy_button_click`; any other key the handler
  hands to the window's `on_key` itself. Rust-only **`CalcLine`** (`calc_line.rs` in the same directory, an
  `InputLine` embedded): `result_selected`, so after *Evaluate* a digit replaces the result and any other printable
  character goes on from it. `Shell::open_calculator` brings the open one forward, else opens one placed as DN put it,
  clamped to the desktop; the console is put away after (the opening's `on_desktop_opened` does it too) where Python
  puts it away first. The sheet's four `CalculatorWindow` rules (byte for byte Python's). Tests:
  `navigator/src/tests/calculator.rs` (Python's `test_calculator.py`, the clipboard read off the fake terminal);
  beyond Python's (mutations showed them uncaught): the number forms and their refusals, each operator's edges and
  every precedence level, `IF`'s laziness and names refused when read, each function, `0^5000`, errors a later step
  would hide, the forms' edges (two's complement bounds, a large float's digits), the result's first key only, the
  buttons, an overflowing *Copy As* form, Shift+Tab, bringing an open calculator forward, a small desktop, the history
  button, Enter from another control. Equivalent mutants left: the zero-base and negative-base checks in `power`, `ln`'s
  `<= 0` and `TAN`'s `cos == 0` (`checked` or nothing reaches them), and `step`'s guards (the window is never in its own
  tab order, and the focus is always inside it). The pty driver's `calc` mode types, evaluates, goes on, copies,
  shows *Error*, tabs, closes and drops the history.
- Ctrl+L information panel (Python's `b5717216f`): **Ctrl+L is DN's `cmDiskInfo`** (`DiskInfo`, already in Manager's
  `keys:` block, now handled by the `Manager` and named by Panel > *Info*, so the key bar's Ctrl row shows *Info*
  enabled): `Manager::switch_view(tree, self.info)`, a third replacement beside the tree and the quick view. nav's
  **`crate::diskinfo`** is the model (`TDiskInfo`/`ReadDiskInfo` read for POSIX): `DiskFacts`, `mount_of` (the longest
  mount holding the directory, `\040` read as a blank), `label_of` (`/dev/disk/by-label`, only for a device under
  `/dev/`), `meminfo` (digits only, as Python's `isdigit`: Rust's `parse` would take `+5`), the resident set from
  `/proc/self/statm`, `disk_usage` (libc `statvfs`, Python's `shutil.disk_usage`), `info_file` (`DirInfo` else
  `File_ID.DIZ`, any case, at most `INFO_LINES`, read as Python's text mode reads lines -- `\n`, `\r\n`, `\r`, an
  undecodable byte U+FFFD), `gather(directory, &Sources)` (Python's keyword paths a `Sources` with a `Default`) and
  `lines(directory, entries, facts, shows)` (`(text, centred)`, `~` runs highlighted, a NUL-led line the information
  file's rule; the thousands from `viewer::group_digits`). Rust-only **`InfoPanel`** (`widgets/manager/info_panel/`:
  `directory`, `entries`, `facts`, `title_margin`, parts `title` and `highlight`; the disk read on the one-worker
  `nav-info` pool, a read for a directory no longer wanted dropped). Python's `show` is **`InfoHandle::show`**, a `Clone`
  handle of the panel's cells (`InfoPanel::handle`), since the manager's `info_follows_panel` effect (registered in
  `Manager::mounted`, over both panels' `path`, `items`, `reload_token` and `found`) cannot hold the tree; a *Find:*
  listing is not described. Options > File Manager > *Information panel* is `DriveInfoSetup` ("Information Panel",
  `widgets/shell/commands.rs`), which the `Shell` answers with the markup+Rust **`DriveInfoDialog(Dialog)`**
  (`widgets/setup/drive_info_dialog/`, DN's `dlgDriveInfoSetup` less EMS and XMS) through `setup_dialog`, saving the
  new **`[drive_info]`** section (`settings::DriveInfoData`, nine booleans, `OPTIONS` in the dialog's order;
  `Settings::sections` is ten). The sheet's four `InfoPanel` rules (byte for byte Python's). Tests:
  `navigator/src/tests/info_panel.rs` (Python's `test_info_panel.py`, the setup test included); beyond Python's
  (mutations showed them uncaught): a short mount line, a trailing-slash mount, the last equal mount winning, a signed
  meminfo number, every line ending, the hundred-line cut, a directory under the information file's name, a label
  only under `/dev/`, the totals without facts, one file and one byte, a directory's size not counted, each volume box
  alone, no blank line before the memory without one, the panel hidden at first, a re-read reading the disk again, a
  listing left undescribed, and what reaches the screen (the highlight and the rule). Equivalent mutants left: the
  stale-read guard (one worker answers in the order asked) and reading `reload_token` (Ctrl+R puts new rows in, so
  `items` already re-runs the effect). The pty driver's `infopanel` mode (the memory and free-space lines off, since
  they differ between the processes) shows the panel, tabs to it and back, follows into `alpha`, unticks *Directory
  Title* in the dialog and shows it gone.
- Read file list (Python's `3c166ba18`): **Alt+V is DN's `cmPanelMakeList`** (nav's `ReadFileList`, untitled, in
  Manager's `keys:` block after Shift+Enter; Panel > *Read file list* names it), enabled on a file only:
  `manager::read_file_list(waker, panel)` reads the list file at the cursor on a `std::thread` through
  **`filefind::read_list(list, here, make_entry)`** (`ReadList`: a line each, `~` a home, relative to the panel's
  directory, a line with `*`, `?` or `[` a mask, a name not there and `..` passed over, a file named twice listed once
  by its `filelink::absolute` path; the whole line is the name, Python's departure from DN's cut at the first
  blank) and shows it as a finished *Find:* listing titled with the list's path, `..` leading back to it (`return_to`);
  nothing there says *No files found*, an unreadable list *Cannot read PATH: reason* (`panel::error_text`). The list is
  read as bytes, as Python's `surrogateescape` text: `filefind::split_lines` is `str.splitlines` (every one of its
  breaks, `\r\n` one, an undecodable byte none) and `strip` is `str.strip` (`isspace`, so `\x1c`..`\x1f` too).
  Python's `glob.glob` is **`filefind::glob`** by hand (sorted by bytes; a magic component against its directory's
  names through `navml::fnmatch::fnmatch_case`, a dot-name only for a pattern that starts with a dot); its `dironly`
  for the components above the last is left out, since nothing is found inside a file anyway. Tests (in
  `tests/find_file.rs`, as Python's): beyond Python's (mutations showed them uncaught) an unreadable list, Alt+V off
  on a directory and the menu's command, the line breaks and blanks, a mask through directories, a dot pattern, a
  bracket, `a/../top.txt` once, `~`. Equivalent mutant left: the task's own directory check (`enables` refuses a
  directory first). The pty driver's `readlist` mode makes a list at the prompt, lists it, goes back by `..`, and
  shows a list naming nothing.
- Colour is split from structure: `navigator/styles/navigator.nss` holds the rules and defines no variable (it does not
  parse alone); `navigator/styles/themes/*.nss` define every variable and no rule, and one is always loaded after it
  (`load_scheme`). `build.rs` compiles every theme in that directory into `nav`, so adding one is dropping the file
  in. The themes are generated by `tools/palconv` (the port of Python's `tools/palconv.py`, std only) from DOS
  Navigator's `COLORS/*.PAL`; its output is byte-identical to Python's, header included, so a theme is re-derived,
  never hand-edited. Every theme carries all 144 entries of DOS Navigator's Colors dialog (`ENTRIES`, from
  `DN.DNR`); `palconv --names DN.DNR` prints that table in Rust, to paste over `ENTRIES` (kept `#[rustfmt::skip]`
  so the paste is exact).

## Progress

Last ported Python commit: `3c166ba18` "Read file list". (`aa4d80685` "GH tests fix" needed no code:
Python's `print_command` bound `shutil.which` as its default when defined, so a test's stand-in never reached it;
Rust's takes `which` as an argument from `Spooler`, which reads `printing::hooks::SPOOLER`, and the print tests pass
with no `lp` or `lpr` on the PATH.) (`6ac687f2b` "Skills" only moves
Python's docs into `.claude/skills/`, and is skipped.) (`nav.sh`, Python's `f3e7d0c55`, runs `nav`
through `cargo run`, where Python's activates the venv; it passes no arguments, as Python's does not.
`a1ab44011` "Falling blocks game from late Soviet Union" only rewords the README. `aee6e70b5` "Pytest fix" needed no code: its fixture runs pytest
from the repository root, and `cargo test` always runs a package's tests from that package's directory. `38c3e0b85` and
`1e6a8fdcd` "readme" touch only docs. `cba790e83` "Screenshot" is skipped, as `1da32abfb` was: it changes only the
screenshot tool and its docs.) `f43ce4387` "Tests fix" only brought Python's tests up to the Edit window step's `no` button and the key bar's
Edit, which the Rust tests already had but for the parser test's "the other three" handlers. `306c06e5a` "Button
design" only swaps the button's markers. `f4570ef00` "file listing colors" regenerated only `default.nss` (the
departures, and the `LIVE` marks `d5a6dcc0b` added); `200d7778d` regenerated them all. `c4a5a686b` "Screenshot
prompt" is skipped, as the other screenshot commits: it changes only the tool and its docs.
Next: `69ae2bb08` "Directory branch". (`c9b684dc4` and `4007bd6e6`, docs and skills only, were skipped.)
Taken early: the subshell half of Python's `dae43e3f3` "Tests fix" (bash 5.3's `bind -X` prints no colon after the
key, so `__nav_keys` rewrites the colon form first), since CI's `ubuntu-latest` moved to 26.04 and its bash 5.3 failed
`an_atuin_up_binding_is_recognised_and_run`; when that commit comes up, only the rest of it is left.

## Commands

- `cargo build --workspace`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace`
- Run: `cargo run -p navigator-fm --bin nav -- [LEFT_DIR] [RIGHT_DIR]` (F10 opens the menu, Alt+X quits; Alt+Z zooms,
  F9 / Shift+F9 cycle, Ctrl+F4 closes the window, the mouse drags a title or the grip); `--theme NAME` picks a
  colour scheme, `--list-themes` names them, `--palette {dos,terminal}` and `--reprogram-palette` decide what a colour name
  paints, `--glyphs {auto,ascii,unicode,nerd}` what the terminal's font is assumed to draw, `--no-dim-modal`
  leaves the screen behind a dialog at full strength
- Regenerate the themes from a DOS Navigator distribution: `cargo run -p palconv -- path/to/DN/COLORS --out
  navigator/styles/themes`; `--dump ONE.PAL` prints one palette's decoded slots instead; `--names path/to/DN.DNR` re-derives the entry table
- One test file: `cargo test -p navkit --test test_screen`; one test: `... --test test_screen only_changed_cells_are_emitted`;
  navigator's: `cargo test -p navigator-fm`; navml's (Python's `test_navml.py`, and the generated fixtures under
  `navml/tests/markup` in `test_nml_generated.rs`, which also holds `test_nml_alias.py`): `cargo test -p navml`; the
  toolchain's (`test_nml_parser/expression/checks/generator/build.py`, `test_nml_sibling.py` as `test_nml_source.rs`):
  `cargo test -p navml-build`
- The generated halves live in `OUT_DIR` (`debug/build/navml-*/out/widgets/*/*_nml.rs` under Cargo's *build*
  directory -- this machine sets `build.build-dir` in `~/.cargo/config.toml`, so it is under
  `/mnt/22TB/cargo-build/`, not `target/`); read them there

## Testing

Python's `tests/test_X.py` is `navkit/tests/test_X.rs` (one integration test per file); `test_nav.py` is
`navigator/src/tests.rs`; `test_windows.py` is navml's `tests/test_windows.rs`. `conftest.py` is `navkit::testing`, behind the `testing` feature (navkit turns it on for its
own tests by depending on itself; navigator in its dev-dependencies):

- `FakeTerminal` implements `TerminalDevice` and records one `frames` entry per flush; clones share the record, so a
  test keeps one to inspect after the run. `frames.len()` counts repaints that wrote output, a `RecordingWidget`'s
  `renders` counts render passes: an unchanged frame renders but writes nothing.
- `run_app_settling(&mut app, actions, settle)` is Python's `settle=` keyword: a timer test lets the loop run a while.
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
The binary to drive is `target/debug/nav` (final outputs stay in `target/`; only intermediates move to the build
directory); check its timestamp, as a stale one compares the wrong code.
