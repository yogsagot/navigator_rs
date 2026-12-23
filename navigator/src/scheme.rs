//! Where a colour scheme comes from.
//!
//! Python's `navigator/scheme.py`.  Colour is split from structure and neither
//! half is authored by hand: `navigator.nss` holds the rules and defines no
//! variable, so it does not parse alone, and a theme defines every variable and
//! no rule.  One is always loaded after the other, which is what this module is
//! for.
//!
//! Kept apart from the widgets that read it: the desktop resolves against a
//! sheet, and a sheet is checked against the properties widgets declare.

use navkit::stylesheet::{Source, Stylesheet, read};

use crate::widgets::manager::panel::Panel;

/// What the screens are made of: the rules, in terms of variables it does
/// not define.  It does not parse on its own; a palette always follows it.
///
/// Compiled into the binary, so `nav` needs no file beside it at run time and
/// an installed copy carries its scheme -- what Python needed a package and
/// `importlib.resources` for.
pub const SCHEME: &str = include_str!("../styles/navigator.nss");

// The palettes, one per colour scheme, each defining every variable the sheet
// above reads.  They are DOS Navigator's own `COLORS/*.PAL` files decoded by
// `tools/palconv`, so retheming is picking one rather than writing one.
include!(concat!(env!("OUT_DIR"), "/themes.rs"));

/// The scheme DOS Navigator itself starts in -- `DEFAULT.PAL`.
pub const DEFAULT_THEME: &str = "default";

/// Every theme that can be asked for by name, sorted.
pub fn theme_names() -> Vec<&'static str> {
    THEMES.iter().map(|(name, _)| *name).collect()
}

/// The rules, with `theme`'s palette merged over them, then `extra`.
///
/// Merged rather than concatenated: the palette is only variable
/// definitions, and those resolve across sheets before any rule is read, so a
/// palette needs no rules of its own and cannot accidentally out-specify one.
/// `extra` is anything [`read`] accepts, loaded last -- a sheet of one's own.
///
/// `border` is not a field of `Style` -- a box-drawing character set is an
/// input to a drawing operation, not an appearance a cell can carry -- so the
/// widget that reads it has to declare it before a sheet may name it.
pub fn load_scheme(theme: &str, extra: &[Source<'_>]) -> Result<Stylesheet, String> {
    let Some((_, palette)) = THEMES.iter().find(|(name, _)| *name == theme) else {
        return Err(format!(
            "no theme '{theme}'; there is {}",
            theme_names().join(", ")
        ));
    };
    // A sheet is checked against the properties widgets declare, so
    // `navigator.nss`'s `icons: auto` cannot be read until `Panel::ICONS` is
    // registered -- the price of catching a misspelled property at its `.nss`
    // line.  Python imports the panel's module here for the same reason, so
    // that no caller has to know; `border` is navkit's and registered from
    // the start.
    Panel::ICONS.register();
    // And every library widget's, because the sheet styles them and the
    // parser refuses a property nobody registered.  One call rather than a
    // list: a list is a thing to forget.
    navml::widgets::register_properties();
    let theme_file = format!("themes/{theme}.nss");
    let mut sources = vec![
        Source::Text {
            name: "navigator.nss",
            text: SCHEME,
        },
        Source::Text {
            name: &theme_file,
            text: palette,
        },
    ];
    sources.extend_from_slice(extra);
    read(&sources).map_err(|error| error.to_string())
}

/// The scheme a desktop that does not ask for a theme resolves against.
///
/// Parsed once per thread, because a sheet is immutable and every such desktop
/// wants the same one -- Python's `@cache`.  Per thread because a sheet holds
/// `Rc`s, as the reactive state does.
pub fn default_scheme() -> Stylesheet {
    thread_local! {
        static SCHEME: Stylesheet = load_scheme(DEFAULT_THEME, &[]).expect("the built-in scheme parses");
    }
    SCHEME.with(Stylesheet::clone)
}
