//! F4's model: DOS Navigator's editor (`MICROED.PAS`, `EDITOR.PAS`) without
//! its widgets.  Python's `navigator/editor/` package.
//!
//! What [`crate::viewer`] is to F3, this module is to F4, and it is several
//! modules because the editor is several things the viewer never had to be:
//! a mutable text ([`document`]), the mapping between that text and the
//! columns it paints ([`columns`]), the edits and their undo ([`buffer`]), and
//! the saving ([`save`]).  Nothing here names a widget, so every rule is tested
//! without an application.
//!
//! **A file round-trips byte for byte**, which is the one deliberate departure
//! from DN underneath everything else: `ReadBlock` expanded tabs, `ModifyLine`
//! trimmed trailing blanks, `WriteBlock` forced one line ending and the loader
//! split a line at 254 characters.  Here a tab stays a tab, a line keeps its
//! own terminator, and a byte that is not UTF-8 survives as an escaped
//! [`document::Code`] -- Python's lone surrogate (`surrogateescape`), which a
//! Rust `char` cannot be -- and is drawn as its CP437 glyph, as the viewer
//! draws it.

pub mod buffer;
pub mod columns;
pub mod document;
pub mod linedraw;
pub mod lock;
pub mod paragraph;
pub mod save;
pub mod search;
