//! Which Nerd Font glyph stands for which kind of file.
//!
//! This is the file manager's vocabulary and not the kit's, which is why it
//! lives here: `navkit` knows what a terminal can *draw* and nothing at all
//! about filenames.  Every codepoint below is in the Private Use Area and will
//! arrive as a replacement box on a terminal without a Nerd Font, so nothing
//! here may be consulted unless `TerminalInfo::glyphs` has reached
//! `GLYPHS_NERD`.  The glyphs are written as escapes, since most editors show
//! them as nothing at all.
//!
//! A note on fidelity, since it cuts against the project's usual rule: DOS
//! Navigator had no icons, and could not have had them -- CP437 has no such
//! glyphs and the original distinguished a directory by colour and by the word
//! `DIR` in the size column, which Navigator still does.  Icons are therefore
//! a deliberate departure rather than a recreation, taken because a terminal
//! that ships the font makes them free, and reversible with `icons: none` in a
//! sheet or `--glyphs unicode` on the command line.

// The generic three.  Everything that is not matched by extension lands on
// `FILE`.
pub const FOLDER: char = '\u{E5FF}'; // nf-custom-folder
pub const PARENT: char = '\u{F062}'; // nf-fa-arrow_up
pub const FILE: char = '\u{F15B}'; // nf-fa-file

/// A dot-file or dot-directory with nothing more specific to say: the outline
/// of [`FILE`] and a folder, faint beside the solid ones as a hidden entry
/// is.  Only the plain cases -- a type mark or a known extension still wins,
/// so `.config.json` is JSON and a dot-link a link.  Font Awesome 4, at the
/// same codepoints in Nerd Fonts 2 and 3.
pub const HIDDEN_FILE: char = '\u{F016}'; // nf-fa-file_o
pub const HIDDEN_FOLDER: char = '\u{F114}'; // nf-fa-folder_o

/// A directory on the Alt+F1/Alt+F2 list.  Font Awesome 4's bookmark, at the
/// same codepoint in Nerd Fonts 2 and 3 -- Material Design's `folder_star`
/// would say "folder" too, but it moved between the two.
pub const BOOKMARKED_FOLDER: char = '\u{F02E}'; // nf-fa-bookmark

/// Extension -> glyph.  Deliberately short: an icon set that guesses at a
/// hundred extensions is mostly wrong in ways nobody notices, and the ones
/// below are the kinds a file manager is actually pointed at.  Keys are
/// lower-cased and carry no dot.
#[rustfmt::skip]
pub const BY_EXTENSION: [(&str, char); 53] = [
    // code
    ("py", '\u{E73C}'),
    ("pyi", '\u{E73C}'),
    ("c", '\u{E61E}'),
    ("h", '\u{F0FD}'),
    ("cpp", '\u{E61D}'),
    ("hpp", '\u{F0FD}'),
    ("rs", '\u{E7A8}'),
    ("go", '\u{E627}'),
    ("js", '\u{E781}'),
    ("ts", '\u{E628}'),
    ("sh", '\u{F489}'),
    ("bash", '\u{F489}'),
    ("pas", '\u{E7B0}'),
    // markup and data
    ("md", '\u{F48A}'),
    ("rst", '\u{F48A}'),
    ("txt", '\u{F15C}'),
    ("html", '\u{F13B}'),
    ("css", '\u{E749}'),
    ("json", '\u{E60B}'),
    ("toml", '\u{E615}'),
    ("yaml", '\u{E615}'),
    ("yml", '\u{E615}'),
    ("xml", '\u{F121}'), // nf-fa-code
    ("nss", '\u{E749}'),
    ("nml", '\u{F121}'), // nf-fa-code
    // archives
    ("zip", '\u{F410}'),
    ("gz", '\u{F410}'),
    ("bz2", '\u{F410}'),
    ("xz", '\u{F410}'),
    ("tar", '\u{F410}'),
    ("rar", '\u{F410}'),
    ("7z", '\u{F410}'),
    // images
    ("png", '\u{F1C5}'),
    ("jpg", '\u{F1C5}'),
    ("jpeg", '\u{F1C5}'),
    ("gif", '\u{F1C5}'),
    ("bmp", '\u{F1C5}'),
    ("svg", '\u{F1C5}'),
    ("ico", '\u{F1C5}'),
    // media
    ("mp3", '\u{F1C7}'),
    ("wav", '\u{F1C7}'),
    ("flac", '\u{F1C7}'),
    ("mp4", '\u{F1C8}'),
    ("mkv", '\u{F1C8}'),
    ("avi", '\u{F1C8}'),
    // documents and the rest
    ("pdf", '\u{F1C1}'),
    ("exe", '\u{F17A}'),
    ("com", '\u{F17A}'),
    ("dll", '\u{F17A}'),
    ("so", '\u{F471}'),
    ("o", '\u{F471}'),
    ("log", '\u{F18D}'),
    ("pal", '\u{F1FC}'),
];

/// A file's *type* -> glyph, keyed by Midnight Commander's one-character
/// mark ([`DirEntry::type_mark`](crate::widgets::manager::panel::DirEntry::type_mark)),
/// so the Nerd tier says with a glyph what the others say with `@` or `*`.
/// The type wins over the extension: an executable `build.sh` is shown as
/// something to run, and a link to a directory as a link.  Drawn only from
/// Font Awesome and Octicons, which Nerd Fonts 2 and 3 both carry at these
/// codepoints.
pub const BY_TYPE: [(char, char); 8] = [
    ('~', '\u{F482}'), // nf-oct-file_symlink_directory
    ('@', '\u{F481}'), // nf-oct-file_symlink_file
    ('!', '\u{F127}'), // nf-fa-chain_broken
    ('*', '\u{F489}'), // nf-oct-terminal
    ('=', '\u{F1E6}'), // nf-fa-plug
    ('-', '\u{F11C}'), // nf-fa-keyboard_o
    ('+', '\u{F0A0}'), // nf-fa-hdd_o
    ('|', '\u{F0EC}'), // nf-fa-exchange
];

/// The glyph for type `mark`, if [`BY_TYPE`] has one.
pub fn by_type(mark: char) -> Option<char> {
    BY_TYPE
        .iter()
        .find(|(known, _)| *known == mark)
        .map(|(_, glyph)| *glyph)
}

/// The glyph for `extension`, if the table has one.
pub fn by_extension(extension: &str) -> Option<char> {
    BY_EXTENSION
        .iter()
        .find(|(known, _)| *known == extension)
        .map(|(_, glyph)| *glyph)
}

/// The glyph standing for an entry called `name`, of type `mark`.
///
/// Takes the fields it needs rather than a `DirEntry` so that it stays
/// testable on its own and imposes nothing on the entry type.  `mark` is
/// `DirEntry::type_mark` (`' '` for a plain file, Python's default); one in
/// [`BY_TYPE`] beats the directory and the extension.  A `bookmarked`
/// directory beats both, a link to one included: it is the place the user
/// named, wherever it leads.  Rust has no default argument, so a caller with
/// no bookmark to say passes false.
pub fn icon_for(name: &str, is_dir: bool, mark: char, bookmarked: bool) -> char {
    if name == ".." {
        return PARENT;
    }
    if bookmarked && is_dir {
        return BOOKMARKED_FOLDER;
    }
    if let Some(glyph) = by_type(mark) {
        return glyph;
    }
    let hidden = name.starts_with('.');
    if is_dir {
        return if hidden { HIDDEN_FOLDER } else { FOLDER };
    }
    let plain = if hidden { HIDDEN_FILE } else { FILE };
    // No dot at all means no extension, and neither does a leading-dot name
    // like `.gitignore`: its stem is empty, so the whole name would be the
    // "extension" and must not match.
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => {
            by_extension(&extension.to_lowercase()).unwrap_or(plain)
        }
        _ => plain,
    }
}
