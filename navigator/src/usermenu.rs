//! F2's user menu: DOS Navigator's `dn.mnu` (USERMENU.PAS), read for POSIX.
//!
//! **The file.**  An item is a line `>N Caption`, *N* its depth from 1; the
//! lines under it, up to the next `>` line, are what choosing it runs.  An item
//! with deeper ones under it is a submenu instead.  `>N` with no caption is a
//! separator.  A caption may mark its letter with `~`, and one starting `F1 `
//! .. `F12 ` is chosen by that key from anywhere in the menu (`CheckFKeys`).
//! In an item's lines, `<Title` titles the box asking for parameters and
//! `<=text` fills it in; either, or a `%3` .. `%9`, has the box asked.  `>>N`
//! was DN's *run through COMMAND.COM's int 2Eh*, and is read as `>N`.
//!
//! **Where it is** (`ExecUserMenu`): F2 looks for `dn.mnu` in the active
//! panel's directory and then in each one above it -- the *local* menu -- and
//! uses the *global* one, `dn.mnu` beside `navigator.ini`, when there is none.
//! F2 in the box changes between the two, F4 edits the one shown.
//!
//! **The macros** (`MakeString`), in captions and in what runs: `!` the active
//! panel's file without its extension, `.!` its extension with the dot, `!\`
//! its directory ending in `/`, `!/` the same without the `/`, `!:` its drive
//! -- nothing, on POSIX; `$`, `.$`, `$\`, `$/` and `$:` the passive panel's;
//! `!!` and `$$` a `!` and a `$`.  So `!.!` is the file's name, and `!\!.!`
//! its whole path.  What runs also has DOS's batch parameters, which
//! COMMAND.COM put in as text and Navigator puts in the same way: `%1` a file
//! listing the active panel's tagged names (or the one at the cursor), `%2`
//! the passive panel's, `%3` .. `%9` the words typed as parameters, `%0` the
//! script, `%%` a `%`.
//!
//! Departures, each for the shell rather than COMMAND.COM:
//!
//! - **What runs is quoted for the shell**: a name with a blank in it is one
//!   word.  Quotes are added only where a name needs them (`shlex.quote`,
//!   [`crate::subshell::shell_quote`]), so a macro needs none around it.
//!   Captions are shown as they are.
//! - **Names keep their case**; DN lowered them, as DOS's were all one case.
//! - **The lines run in the console's own shell**, sourced, as though typed:
//!   they are that shell's language, a `cd` among them stays, and `$` has to
//!   be written `$$` to reach the shell, as it had in DN.  A line starting `;`
//!   is a comment, and a blank one is dropped.
//!
//! Python matches the macros with a regex; here they are read by hand, one
//! pass, longest first where two share a start.

use std::path::{Path, PathBuf};

use crate::subshell::shell_quote;
use crate::widgets::editor::margins_dialog::margins_dialog::integer;

/// The file's name, local and global alike, as DN's was.
pub const MENU_NAME: &str = "dn.mnu";

/// One panel, as the macros see it: the file at its cursor, and its list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub directory: String,
    pub name: String,
    pub extension: String,
    /// The file listing its tagged names, or `-` without one (DN's).
    pub list_file: String,
}

impl Default for Side {
    fn default() -> Side {
        Side {
            directory: String::new(),
            name: String::new(),
            extension: String::new(),
            list_file: "-".to_string(),
        }
    }
}

impl Side {
    /// `file_name` in `directory`, split as `FSplit` split it.
    pub fn of(directory: &Path, file_name: Option<&str>, list_file: &str) -> Side {
        let (name, extension) = split(file_name.unwrap_or(""));
        Side {
            directory: directory.to_string_lossy().into_owned(),
            name: name.to_string(),
            extension: extension.to_string(),
            list_file: list_file.to_string(),
        }
    }
}

/// `FSplit`'s name and extension; a dot-file's dot is its name's.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && name != ".." => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    }
}

/// A `>N` line: its depth, its caption, and where it is in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub level: i64,
    pub caption: String,
    /// The index of its line in [`Menu::lines`].
    pub line: usize,
    pub children: Vec<Entry>,
}

impl Entry {
    pub fn is_line(&self) -> bool {
        self.caption.is_empty() && self.children.is_empty()
    }

    /// `f5` for a caption starting `F5 `; None without one.
    pub fn fkey(&self) -> Option<String> {
        let rest = self.caption.strip_prefix(['f', 'F'])?;
        let bytes = rest.as_bytes();
        let digits = match bytes {
            [b'1', b'0'..=b'2', b' ', ..] => 2,
            [b'1'..=b'9', b' ', ..] => 1,
            _ => return None,
        };
        Some(format!("f{}", &rest[..digits]))
    }
}

/// An item's lines, and whether and how to ask for parameters first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Commands {
    pub lines: Vec<String>,
    pub asks: bool,
    pub title: String,
    pub default: String,
}

/// A read `dn.mnu`: its lines, and its items as a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub path: PathBuf,
    pub is_global: bool,
    pub lines: Vec<String>,
    pub items: Vec<Entry>,
}

impl Menu {
    /// Every item, depth first, in the file's order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn walk(&self) -> Vec<&Entry> {
        fn visit<'a>(entries: &'a [Entry], found: &mut Vec<&'a Entry>) {
            for entry in entries {
                found.push(entry);
                visit(&entry.children, found);
            }
        }
        let mut found = Vec::new();
        visit(&self.items, &mut found);
        found
    }

    /// What choosing `entry` runs: its lines, up to the next `>` line.
    pub fn commands(&self, entry: &Entry) -> Commands {
        let mut commands = Commands::default();
        for raw in self.lines.iter().skip(entry.line + 1) {
            let text = raw.trim();
            if text.starts_with('>') {
                break;
            }
            if text.is_empty() || text.starts_with(';') {
                continue;
            }
            if let Some(rest) = text.strip_prefix('<') {
                commands.asks = true;
                match rest.strip_prefix('=') {
                    Some(default) => commands.default = default.to_string(),
                    None => commands.title = rest.trim_start().to_string(),
                }
                continue;
            }
            commands.asks = commands.asks || names_a_parameter(text);
            commands.lines.push(text.to_string());
        }
        commands
    }
}

/// Whether `text` has a `%3` .. `%9` not after a `%`: Python's
/// `(?<!%)%[3-9]`.
fn names_a_parameter(text: &str) -> bool {
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(1)).any(|at| {
        bytes[at] == b'%'
            && (b'3'..=b'9').contains(&bytes[at + 1])
            && (at == 0 || bytes[at - 1] != b'%')
    })
}

/// `text` as a menu: every `>N` line, nested by *N*.
pub fn parse(text: &str, path: &Path, is_global: bool) -> Menu {
    let lines: Vec<String> = navml::widgets::dialog::input_line::input_line::split_lines(text)
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut root: Vec<Entry> = Vec::new();
    // The path of indices to the item last added, with each one's level.
    let mut stack: Vec<(usize, i64)> = Vec::new();
    for (index, raw) in lines.iter().enumerate() {
        let Some(rest) = raw.trim().strip_prefix('>') else {
            continue;
        };
        let rest = rest.strip_prefix('>').unwrap_or(rest);
        let (number, caption) = rest.split_once(' ').unwrap_or((rest, ""));
        let Some(level) = integer(number) else {
            continue;
        };
        if level <= 0 {
            continue;
        }
        while stack.last().is_some_and(|&(_, above)| above >= level) {
            stack.pop();
        }
        let mut siblings = &mut root;
        for &(at, _) in &stack {
            siblings = &mut siblings[at].children;
        }
        siblings.push(Entry {
            level,
            caption: caption.to_string(),
            line: index,
            children: Vec::new(),
        });
        stack.push((siblings.len() - 1, level));
    }
    Menu {
        path: path.to_path_buf(),
        is_global,
        lines,
        items: root,
    }
}

/// The global `dn.mnu`: beside `navigator.ini`, where DN's was beside DN.
pub fn global_menu() -> PathBuf {
    crate::settings::config_dir().join(MENU_NAME)
}

/// The nearest `dn.mnu` in `start` or a directory above it, or None.
pub fn local_menu(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|directory| directory.join(MENU_NAME))
        .find(|candidate| candidate.is_file())
}

/// Which menu F2 shows from `start`: the local one, else `global`.
///
/// `(path, is_global)`, or None when neither exists (`dlMNUNotFound`).
/// Touches the file system: run it on a thread.  Python asks for the global
/// path itself; here it is passed, since where it is is read on the loop's
/// thread ([`global_menu`]).
pub fn find_menu(start: &Path, global: &Path, want_global: bool) -> Option<(PathBuf, bool)> {
    if !want_global && let Some(local) = local_menu(start) {
        return Some((local, false));
    }
    global.is_file().then(|| (global.to_path_buf(), true))
}

/// What the parameters and the script are, for [`expand`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Extra<'a> {
    /// `%0`.
    pub script: &'a str,
    /// The words `%3` .. `%9` take.
    pub params: &'a str,
}

/// `text` with its macros put in: quoted for the shell unless `quote` is off.
///
/// One pass, so what a macro puts in -- a name with a `%` or a `!` in it --
/// is never read as another.
pub fn expand(text: &str, active: &Side, passive: &Side, extra: Extra, quote: bool) -> String {
    let words: Vec<&str> = extra.params.split_whitespace().collect();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        match token(rest, active, passive, extra, &words) {
            Some((length, value, may_quote)) => {
                if quote && may_quote && !value.is_empty() {
                    out.push_str(&shell_quote(&value));
                } else {
                    out.push_str(&value);
                }
                rest = &rest[length..];
            }
            None => {
                out.push(first);
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    out
}

/// The macro `text` starts with: how long it is, what it puts in, and whether
/// that may be quoted -- the literals and the typed words may not.
fn token(
    text: &str,
    active: &Side,
    passive: &Side,
    extra: Extra,
    words: &[&str],
) -> Option<(usize, String, bool)> {
    let bytes = text.as_bytes();
    let side = |mark: u8| if mark == b'!' { active } else { passive };
    Some(match (bytes[0], bytes.get(1).copied()) {
        (b'$', Some(b'$')) => (2, "$".to_string(), false),
        (b'!', Some(b'!')) => (2, "!".to_string(), false),
        (b'%', Some(b'%')) => (2, "%".to_string(), false),
        (b'.', Some(mark @ (b'!' | b'$'))) => (2, side(mark).extension.clone(), true),
        (mark @ (b'!' | b'$'), Some(kind @ (b':' | b'\\' | b'/'))) => {
            let directory = side(mark).directory.as_str();
            let value = match kind {
                b':' => String::new(),
                b'\\' if directory.ends_with('/') => directory.to_string(),
                b'\\' => format!("{directory}/"),
                _ if directory == "/" => directory.to_string(),
                _ => directory.trim_end_matches('/').to_string(),
            };
            (2, value, true)
        }
        (mark @ (b'!' | b'$'), _) => (1, side(mark).name.clone(), true),
        (b'%', Some(digit @ b'0'..=b'9')) => match digit - b'0' {
            0 => (2, extra.script.to_string(), true),
            1 => (2, active.list_file.clone(), true),
            2 => (2, passive.list_file.clone(), true),
            number => {
                let word = words.get(usize::from(number - 3)).copied().unwrap_or("");
                (2, word.to_string(), false)
            }
        },
        _ => return None,
    })
}

/// What the box shows for `entry`: its macros in, nothing quoted.
pub fn caption(entry: &Entry, active: &Side, passive: &Side) -> String {
    expand(&entry.caption, active, passive, Extra::default(), false)
}

/// The script an item runs: its lines with every macro and parameter in.
pub fn script_text(
    commands: &Commands,
    active: &Side,
    passive: &Side,
    script: &str,
    params: &str,
) -> String {
    let extra = Extra { script, params };
    commands
        .lines
        .iter()
        .map(|line| expand(line, active, passive, extra, true) + "\n")
        .collect()
}
