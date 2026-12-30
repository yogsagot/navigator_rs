//! Alt+L's list file: DOS Navigator's `MakeListFile` (FILECOPY.PAS).
//!
//! One line per file -- its name, or its whole path -- or, given an
//! *action*, one line per file for each of the action's `;`-separated
//! templates (`;;` is a `;`): a script built from the selection.  A
//! template's macros are the user menu's for one file: `!` its name without
//! the extension, `.!` the extension, `!\` its directory ending in `/`, `!/`
//! the same without, `!:` its drive (nothing, on POSIX), `!!` a `!`.  A
//! template with none of them is followed by the file, as `cp` becomes
//! `cp name`.
//!
//! Path names go in with *Store path names*, or, with *Autodetermine*, for a
//! file whose directory is not the list's -- and then a template naming the
//! file without its directory gets `!\` put in before the name, as DN did.
//!
//! Departures, the user menu's ([`crate::usermenu`]): in an action's lines
//! every value is quoted for the shell where it needs it, a plain list keeps
//! names as they are; `.!` of a name without an extension is nothing, where
//! DN's was `.` -- `README.` is not `README` here.  Python matches the macros
//! with a regex; they are read by hand here, longest first as its
//! alternatives are tried.

use std::path::{Path, PathBuf};

use crate::subshell::shell_quote;

/// What the *File name* line holds when its history is empty: DN's
/// `DNLIST.BAT`, which a POSIX shell would not run as one.
pub const DEFAULT_NAME: &str = "dnlist.txt";

/// The two boxes, as DN's `Options` bits.
pub const STORE_PATHS: i64 = 1;
pub const AUTO_PATHS: i64 = 2;

/// The macros, in the order Python's alternatives try them.
const TOKENS: &[&str] = &["!!", "!\\", "!/", "!:", ".!", "!"];

/// The macros that name the directory.
const DIRECTORY: &[&str] = &["!\\", "!/", "!:"];

/// `action` split at `;`, `;;` kept as one; empty for no action.
pub fn templates(action: &str) -> Vec<String> {
    let action = action.trim_end();
    if action.is_empty() {
        return Vec::new();
    }
    action
        .replace(";;", "\0")
        .split(';')
        .map(|part| part.replace('\0', ";"))
        .collect()
}

/// `name` split before its last dot: none for a dot-file or no dot.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    }
}

/// `!\` put before the file's name in `template`, where DN found room.
fn force_directory(template: &str) -> String {
    let masked = template.replace("!!", "\0\0");
    if DIRECTORY.iter().any(|macro_| masked.contains(macro_)) {
        return template.to_string();
    }
    let at = match masked.find(".!") {
        Some(at) => {
            if at == 0 || masked.as_bytes()[at - 1] != b'!' {
                return template.to_string(); // nowhere to put it (`Fail`)
            }
            at - 1
        }
        None => match masked.find('!') {
            Some(at) => at,
            None => return template.to_string(),
        },
    };
    format!("{}!\\{}", &template[..at], &template[at..])
}

/// `template` for `path`: its macros in, or the file after it.
pub fn line(template: &str, path: &Path, with_path: bool, forced: bool) -> String {
    let template = if forced {
        force_directory(template)
    } else {
        template.to_string()
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, extension) = split(&name);
    let directory = path
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut used = false;
    let mut text = String::new();
    let mut rest = template.as_str();
    while !rest.is_empty() {
        let Some(token) = TOKENS.iter().find(|token| rest.starts_with(**token)) else {
            let next = rest.chars().next().expect("a character");
            text.push(next);
            rest = &rest[next.len_utf8()..];
            continue;
        };
        rest = &rest[token.len()..];
        if *token == "!!" {
            text.push('!');
            continue;
        }
        used = true;
        let found = match *token {
            "!\\" if directory.ends_with('/') => directory.clone(),
            "!\\" => format!("{directory}/"),
            "!/" => directory.clone(),
            "!:" => String::new(),
            ".!" => extension.to_string(),
            _ => stem.to_string(),
        };
        if !found.is_empty() {
            text.push_str(&shell_quote(&found));
        }
    }
    if used {
        return text;
    }
    let target = if with_path {
        path.to_string_lossy().into_owned()
    } else {
        name
    };
    format!("{} {}", template.trim_end(), shell_quote(&target))
}

/// The list file's lines for `files`, written into `list_dir`.
pub fn make_lines(files: &[PathBuf], action: &str, list_dir: &Path, options: i64) -> Vec<String> {
    let parts = templates(action);
    let mut found = Vec::new();
    for path in files {
        let elsewhere = options & AUTO_PATHS != 0 && path.parent() != Some(list_dir);
        let with_path = options & STORE_PATHS != 0 || elsewhere;
        if parts.is_empty() {
            found.push(if with_path {
                path.to_string_lossy().into_owned()
            } else {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            continue;
        }
        found.extend(
            parts
                .iter()
                .map(|part| line(part, path, with_path, elsewhere)),
        );
    }
    found
}
