//! Which colour class a panel row takes: the file's type, or else its
//! category.
//!
//! Two traditions meet here, and the listing needs both.  DOS Navigator
//! coloured a row by *category* -- the Colors dialog's *File Panel >
//! Highlight* group gives Executables \[173\] and Archives \[174\] a slot
//! each, and Custom 1 to 5 \[175-181\] were coloured by masks the user typed
//! into *Highlight groups* (`SetHighlightGroups`, COLORS.PAS).  Midnight
//! Commander colours a row by *type*: a symlink, a stale one, a device, a
//! socket or a FIFO, an executable.  A POSIX listing is full of the second
//! kind, which DOS had none of.
//!
//! So a row gets at most one class from here, and the type wins: an
//! executable `build.sh` is something to run before it is source, and a link
//! to an archive is a link.  That is the rule [`crate::icons::BY_TYPE`]
//! already follows, so an icon and a colour never disagree about what an
//! entry is.  A directory is the panel's own `.directory` and takes no
//! category -- a directory called `backup.zip` is not an archive -- but a
//! symlink to one does take `symlink`, beside `.directory`.
//!
//! The classes are the file manager's vocabulary and not the kit's, which is
//! why this lives beside `icons`; `navigator.nss` gives each one a colour.
//! The masks are matched here too, as *Select group* reads them.

use std::collections::HashMap;
use std::sync::OnceLock;

/// A file's *type* -> class, keyed by Midnight Commander's one-character
/// mark (`DirEntry::type_mark`).  `/` is missing on purpose: a plain
/// directory is already `.directory`.
pub const BY_TYPE: [(char, &str); 8] = [
    ('*', "executable"),
    ('@', "symlink"),
    ('~', "symlink"),
    ('!', "stale-link"),
    ('-', "device"),
    ('+', "device"),
    ('=', "special"),
    ('|', "special"),
];

/// Category -> mask, in DN's own mask syntax (`;`-separated shell patterns,
/// matched without regard to case, as *Select group* reads them).  The first
/// category that matches wins, so the order is the precedence.  `archive` is
/// DN's; the rest are the custom groups DN left to the user, filled in with
/// the kinds a file manager is actually pointed at.
pub const CATEGORIES: [(&str, &str); 6] = [
    (
        "archive",
        "*.zip;*.tar;*.gz;*.tgz;*.bz2;*.tbz;*.tbz2;*.xz;*.txz;*.zst;*.lz;*.lzma;*.z;\
         *.7z;*.rar;*.arj;*.lha;*.lzh;*.cab;*.ace;*.zoo;*.cpio;*.deb;*.rpm;*.apk;\
         *.jar;*.war;*.whl;*.iso;*.img;*.dmg",
    ),
    (
        "image",
        "*.png;*.jpg;*.jpeg;*.gif;*.bmp;*.svg;*.webp;*.ico;*.tif;*.tiff;*.psd;*.xcf;\
         *.pcx;*.tga;*.heic;*.avif;*.raw;*.cr2;*.nef",
    ),
    (
        "media",
        "*.mp3;*.flac;*.ogg;*.oga;*.opus;*.wav;*.m4a;*.aac;*.wma;*.mid;*.midi;*.mod;\
         *.mp4;*.mkv;*.avi;*.mov;*.webm;*.wmv;*.flv;*.mpg;*.mpeg;*.m4v;*.ogv",
    ),
    (
        "document",
        "*.pdf;*.doc;*.docx;*.odt;*.rtf;*.xls;*.xlsx;*.ods;*.csv;*.ppt;*.pptx;*.odp;\
         *.epub;*.djvu;*.ps;*.md;*.rst;*.txt;*.tex",
    ),
    (
        "source",
        "*.py;*.pyi;*.c;*.h;*.cc;*.cpp;*.cxx;*.hpp;*.rs;*.go;*.js;*.mjs;*.ts;*.java;\
         *.kt;*.cs;*.rb;*.pl;*.php;*.lua;*.pas;*.inc;*.asm;*.s;*.sh;*.bash;*.zsh;\
         *.nml;*.nss",
    ),
    ("temp", "*~;*.bak;*.tmp;*.temp;*.swp;*.swo;*.orig;*.rej;#*#"),
];

/// `mask`'s patterns: `;`-separated, blanks dropped.
pub fn patterns(mask: &str) -> Vec<String> {
    mask.split(';')
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(String::from)
        .collect()
}

/// [`CATEGORIES`] split once for [`category_of`]: a plain `*.ext` -- nearly
/// every pattern -- becomes an extension lookup, and the rest (`*~`, `#*#`)
/// are kept to be matched in order.
struct Index {
    by_extension: HashMap<String, &'static str>,
    others: Vec<(&'static str, Vec<String>)>,
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut by_extension = HashMap::new();
        let mut others = Vec::new();
        for (category, mask) in CATEGORIES {
            let mut rest = Vec::new();
            for pattern in patterns(mask) {
                let extension = pattern.get(2..).unwrap_or("").to_lowercase();
                if pattern.starts_with("*.") && !extension.contains(['*', '?', '[', '.', ';']) {
                    by_extension.entry(extension).or_insert(category);
                } else {
                    rest.push(pattern);
                }
            }
            if !rest.is_empty() {
                others.push((category, rest));
            }
        }
        Index {
            by_extension,
            others,
        }
    })
}

/// The colour class for an entry called `name`, of type `mark`, or `None`.
///
/// Takes the fields it needs rather than a `DirEntry`, as
/// [`crate::icons::icon_for`] does.  `mark` is `DirEntry::type_mark`; one in
/// [`BY_TYPE`] beats the category.  A plain directory and `..` have none.
///
/// A pattern that is not a plain `*.ext` is tried after every extension,
/// whichever category it belongs to -- `*~` does not outrank `*.zip` by being
/// written first, since no name can end in both.  Python caches the answer
/// per name (`lru_cache`); here the extension lookup is a hash, and only the
/// two odd patterns are matched per row.
pub fn category_of(name: &str, is_dir: bool, mark: char) -> Option<&'static str> {
    if name == ".." {
        return None;
    }
    if let Some(&(_, class)) = BY_TYPE.iter().find(|(type_mark, _)| *type_mark == mark) {
        return Some(class);
    }
    if is_dir {
        return None;
    }
    let index = index();
    if let Some((stem, extension)) = name.rsplit_once('.')
        && !stem.is_empty()
        && let Some(&found) = index.by_extension.get(&extension.to_lowercase())
    {
        return Some(found);
    }
    index
        .others
        .iter()
        .find(|(_, rest)| matches(name, rest))
        .map(|&(category, _)| category)
}

/// Whether `name` matches any of `patterns`, as a POSIX shell's glob would.
///
/// A departure from DN's `InMask`, which folded case and let `*.*` match a
/// name with no dot, as DOS did: here case counts and `*.*` needs a dot,
/// since `README` and `readme` are two files.  Colouring by type still
/// ignores the extension's case ([`category_of`]), which is a matter of
/// display, not of which files an operation takes.
pub fn matches(name: &str, patterns: &[String]) -> bool {
    let name: Vec<char> = name.chars().collect();
    patterns.iter().any(|pattern| {
        let pattern: Vec<char> = pattern.chars().collect();
        fnmatch(&name, &pattern)
    })
}

/// Python's `fnmatch.fnmatchcase`: `*`, `?`, `[seq]` and `[!seq]` (with
/// ranges), anything else literal, and a `[` that never closes literal too.
fn fnmatch(name: &[char], pattern: &[char]) -> bool {
    match pattern.first() {
        None => name.is_empty(),
        Some('*') => (0..=name.len()).any(|skip| fnmatch(&name[skip..], &pattern[1..])),
        Some('?') => !name.is_empty() && fnmatch(&name[1..], &pattern[1..]),
        Some('[') => match bracket(pattern) {
            Some((set, negated, length)) => {
                let Some(&first) = name.first() else {
                    return false;
                };
                let inside = set.iter().any(|&(low, high)| low <= first && first <= high);
                inside != negated && fnmatch(&name[1..], &pattern[length..])
            }
            None => name.first() == Some(&'[') && fnmatch(&name[1..], &pattern[1..]),
        },
        Some(&literal) => name.first() == Some(&literal) && fnmatch(&name[1..], &pattern[1..]),
    }
}

/// A bracket expression's members, each an inclusive range.
type Ranges = Vec<(char, char)>;

/// The bracket expression at the head of `pattern`: its ranges, whether it
/// is negated, and how many characters it took -- `None` if it never
/// closes.  A `]` first in the set is a member, as `fnmatch` reads it.
fn bracket(pattern: &[char]) -> Option<(Ranges, bool, usize)> {
    let mut index = 1;
    let negated = pattern.get(index) == Some(&'!');
    if negated {
        index += 1;
    }
    let start = index;
    let mut set = Vec::new();
    loop {
        let &char = pattern.get(index)?;
        if char == ']' && index > start {
            return Some((set, negated, index + 1));
        }
        if pattern.get(index + 1) == Some(&'-')
            && let Some(&high) = pattern.get(index + 2)
            && high != ']'
        {
            set.push((char, high));
            index += 3;
        } else {
            set.push((char, char));
            index += 1;
        }
    }
}
