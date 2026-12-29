//! Bookmarks: the directories Alt+F1, Alt+F2 and Alt+C offer.
//!
//! **A departure.**  DOS Navigator's `cmChangeLeft`/`cmChangeRight` and the
//! panel's `cmChangeDrive` ran `SelectDrive`: a box of drive letters over the
//! panel, the panel's own drive selected, and the letter chosen sent the panel
//! to that drive.  A POSIX file system has one root and no letters, so the same
//! box lists bookmarked directories instead, and its last entry adds the
//! panel's directory to them -- or, if it is one already, removes it.
//!
//! **The first set is written once**, the first time Navigator opens a
//! database without it: the home directory, the desktop folders in it that
//! exist (`xdg-user-dirs`' names where `user-dirs.dirs` gives them, the English
//! ones otherwise), and every directory under `/mnt` and `/media`.  A
//! [`Marker`] row records that it was, so a user who removes every bookmark
//! keeps an empty list rather than getting the defaults back.
//!
//! **The mounts are read again every time the box opens**
//! ([`mounted_places`]): whatever is mounted under `/mnt`, `/media` or
//! `/run/media/$USER` now and is not bookmarked is offered below the
//! bookmarks, unstored, as DN's box offered the drives there were at the time
//! it opened.
//!
//! The rows are [`Bookmark`]s; a path is stored absolute, case and all, as the
//! file histories store theirs.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use navkit::database::{DatabaseError, Model, shared};

use crate::models::bookmark::Bookmark;
use crate::models::marker::Marker;

/// The [`Marker`] that says the first set has been written.
pub const SEEDED: &str = "bookmarks seeded";

/// The desktop folders, in the order they are offered: the `XDG_*_DIR` name
/// `user-dirs.dirs` gives each, and the folder to look for without one.
pub const USER_DIRS: [(&str, &str); 6] = [
    ("XDG_DESKTOP_DIR", "Desktop"),
    ("XDG_DOCUMENTS_DIR", "Documents"),
    ("XDG_DOWNLOAD_DIR", "Downloads"),
    ("XDG_MUSIC_DIR", "Music"),
    ("XDG_PICTURES_DIR", "Pictures"),
    ("XDG_VIDEOS_DIR", "Videos"),
];

/// The name a directory is bookmarked under: absolute, nothing else changed.
pub fn key_of(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// `text` split as a POSIX shell splits words, Python's `shlex.split`: `None`
/// for a quote left open or a backslash at the end.
///
/// Inside double quotes a backslash escapes only `"` and `\`, as `shlex`'s
/// `escapedquotes` has it; inside single quotes nothing is special.
fn shell_words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            ' ' | '\t' | '\n' | '\r' => {
                if let Some(done) = word.take() {
                    words.push(done);
                }
            }
            '\\' => word.get_or_insert_default().push(characters.next()?),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match characters.next()? {
                        '\'' => break,
                        other => word.push(other),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match characters.next()? {
                        '"' => break,
                        '\\' => {
                            let next = characters.next()?;
                            if next != '"' && next != '\\' {
                                word.push('\\');
                            }
                            word.push(next);
                        }
                        other => word.push(other),
                    }
                }
            }
            other => word.get_or_insert_default().push(other),
        }
    }
    words.extend(word);
    Some(words)
}

/// What `user-dirs.dirs` names, as `xdg-user-dirs-update` writes it.
///
/// Lines are `XDG_DESKTOP_DIR="$HOME/Desktop"`: a shell assignment whose
/// value is either `$HOME/` and a relative path or an absolute one.  A file
/// that is missing or unreadable names nothing.
pub fn read_user_dirs(home: &Path, config_home: &Path) -> Vec<(String, PathBuf)> {
    let Ok(text) = std::fs::read_to_string(config_home.join("user-dirs.dirs")) else {
        return Vec::new();
    };
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let Some(words) = shell_words(value) else {
            continue;
        };
        let [value] = words.as_slice() else {
            continue;
        };
        let path = if value == "$HOME" || value.starts_with("$HOME/") {
            home.join(value.get("$HOME/".len()..).unwrap_or(""))
        } else if value.starts_with('/') {
            PathBuf::from(value)
        } else {
            continue;
        };
        let name = name.trim().to_string();
        // A name given twice keeps the last, as a dict's assignment does.
        match found.iter_mut().find(|(known, _)| *known == name) {
            Some(entry) => entry.1 = path,
            None => found.push((name, path)),
        }
    }
    found
}

/// `path`'s subdirectories, sorted; none if it cannot be read.
fn subdirectories(path: &Path) -> Vec<PathBuf> {
    let Ok(listing) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = listing
        .flatten()
        .map(|entry| entry.path())
        .filter(|child| child.is_dir())
        .collect();
    found.sort();
    found
}

/// Where the first set is looked for: Python's `default_bookmarks` keywords.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    pub config_home: PathBuf,
    pub mnt: PathBuf,
    pub media: PathBuf,
    /// Where Fedora's and Arch's udisks mounts: `/run/media/$USER/..`.
    pub run_media: PathBuf,
    pub user: String,
}

impl Places {
    /// This user's: the home directory, `$XDG_CONFIG_HOME` (else
    /// `~/.config`), `/mnt`, `/media`, and the login name.
    pub fn of_this_user() -> Places {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map_or_else(|| home.join(".config"), PathBuf::from);
        Places {
            user: login_name(&home),
            home,
            config_home,
            mnt: PathBuf::from("/mnt"),
            media: PathBuf::from("/media"),
            run_media: PathBuf::from("/run/media"),
        }
    }
}

/// Python's `getpass.getuser()`: the first of `LOGNAME`, `USER`, `LNAME` and
/// `USERNAME` that is set, else the password database's name for this user,
/// else the home directory's name.
fn login_name(home: &Path) -> String {
    for variable in ["LOGNAME", "USER", "LNAME", "USERNAME"] {
        if let Some(value) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
            return value.to_string_lossy().into_owned();
        }
    }
    // SAFETY: `getuid` has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let name = crate::fileattr::user_name(uid);
    if name == uid.to_string() {
        home.file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    } else {
        name
    }
}

/// The directories where drives are mounted, mounted or not.
///
/// `/media/$USER` is where udisks mounts a desktop's removable drives
/// (`/run/media/$USER` on Fedora and Arch), so it is the drives under it that
/// are offered, not the folder itself; anything else directly in `/media` --
/// Debian's `/media/cdrom` -- is offered as it is.
fn mount_directories(places: &Places) -> Vec<PathBuf> {
    let mut found = subdirectories(&places.mnt);
    for child in subdirectories(&places.media) {
        if child.file_name().is_some_and(|name| *name == *places.user) {
            found.extend(subdirectories(&child));
        } else {
            found.push(child);
        }
    }
    found.extend(subdirectories(&places.run_media.join(&places.user)));
    found
}

/// A `/proc/self/mounts` path with its octal escapes (`\040` for a space)
/// undone, as bytes: a mount point need not be UTF-8.
fn unescape_mount(field: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(field.len());
    let mut index = 0;
    while index < field.len() {
        let digits = field.get(index + 1..index + 4);
        if field[index] == b'\\'
            && let Some(digits) = digits
            && digits.iter().all(|digit| (b'0'..=b'7').contains(digit))
        {
            let value = digits
                .iter()
                .fold(0u32, |value, digit| value * 8 + u32::from(digit - b'0'));
            if let Ok(byte) = u8::try_from(value) {
                out.push(byte);
                index += 4;
                continue;
            }
        }
        out.push(field[index]);
        index += 1;
    }
    out
}

/// What is mounted under `/mnt`, `/media` and `/run/media/$USER` now, read
/// from `mounts` (`/proc/self/mounts`).
///
/// So an empty mount point is not offered; a system without `/proc` gets
/// every directory where a drive would be instead, as the first set does.
/// Only direct children count: a drive is mounted at `/mnt/usb`, and what is
/// mounted inside it is the drive's business.
pub fn mounted_places(mounts: &Path, places: &Places) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    let Ok(text) = std::fs::read(mounts) else {
        return mount_directories(places);
    };
    let own = places.media.join(&places.user);
    let parents = [
        places.mnt.clone(),
        places.media.clone(),
        own.clone(),
        places.run_media.join(&places.user),
    ];
    let mut found: Vec<PathBuf> = Vec::new();
    for line in text.split(|&byte| byte == b'\n') {
        let mut fields = line
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty());
        let (Some(_), Some(point)) = (fields.next(), fields.next()) else {
            continue;
        };
        let point = PathBuf::from(std::ffi::OsStr::from_bytes(&unescape_mount(point)));
        if point
            .parent()
            .is_some_and(|parent| parents.iter().any(|p| p == parent))
            && point != own
            && !found.contains(&point)
        {
            found.push(point);
        }
    }
    found.sort();
    found
}

/// What is mounted now, for the box: [`mounted_places`] of this system,
/// unless a test has said what is (`hooks::MOUNTED`, where Python's tests
/// monkeypatch the function).
///
/// The bookmarks box reads the stand-in and the table apart, since it looks
/// at the mounts on a thread ([`mounted_places_here`]); kept as the one call
/// for code on the loop.
#[allow(dead_code)]
pub fn mounted_now() -> Vec<PathBuf> {
    hooks::MOUNTED
        .with(|mounted| mounted.borrow().clone())
        .unwrap_or_else(mounted_places_here)
}

/// [`mounted_places`] of this system, with no stand-in: what a thread runs.
pub fn mounted_places_here() -> Vec<PathBuf> {
    mounted_places(Path::new("/proc/self/mounts"), &Places::of_this_user())
}

/// What a test sets in place of the system's.
pub mod hooks {
    use std::cell::RefCell;
    use std::path::PathBuf;

    thread_local! {
        /// The mounts [`super::mounted_now`] answers; `None` reads the
        /// system's.
        pub static MOUNTED: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(None) };
    }
}

/// The first set, in the order it is offered.
///
/// A desktop folder `user-dirs.dirs` points at the home directory itself is
/// how it says "none", and is left out; the drives are
/// [`mount_directories`]'.
pub fn default_bookmarks(places: &Places) -> Vec<PathBuf> {
    let home = &places.home;
    let named = read_user_dirs(home, &places.config_home);
    let mut found = vec![home.clone()];
    for (variable, folder) in USER_DIRS {
        let path = named
            .iter()
            .find(|(name, _)| name == variable)
            .map_or_else(|| home.join(folder), |(_, path)| path.clone());
        if path != *home && path.is_dir() {
            found.push(path);
        }
    }
    found.extend(mount_directories(places));
    let mut unique: Vec<PathBuf> = Vec::new();
    for path in found {
        if !unique.contains(&path) {
            unique.push(path);
        }
    }
    unique
}

/// Write the first set unless it has been written before; true if it was
/// now.  `paths` stands for Python's argument; `None` is the first set.
pub fn seed_bookmarks(paths: Option<&[PathBuf]>) -> Result<bool, DatabaseError> {
    shared()
        .transaction(|| {
            if Marker::filter("name", SEEDED).exists()? {
                return Ok(false);
            }
            let defaults;
            let paths = match paths {
                Some(paths) => paths,
                None => {
                    defaults = default_bookmarks(&Places::of_this_user());
                    &defaults
                }
            };
            for path in paths {
                add_bookmark(path)?;
            }
            Marker {
                name: SEEDED.to_string(),
                ..Marker::default()
            }
            .create()?;
            Ok(true)
        })
        .inspect(|&seeded| {
            if seeded {
                forget();
            }
        })
}

/// Every bookmark, in the order the box lists them.
///
/// Reading them all refreshes [`bookmarked_paths`] too, so a bookmark
/// another Navigator added shows in the panels once this one's box opens.
pub fn bookmarks() -> Result<Vec<Bookmark>, DatabaseError> {
    let rows = Bookmark::query().order("seq").all()?;
    let paths = rows.iter().map(|row| row.path.clone()).collect();
    KNOWN.with(|known| *known.borrow_mut() = Some((shared().generation(), Rc::new(paths))));
    Ok(rows)
}

thread_local! {
    /// The connection [`bookmarked_paths`] was read from
    /// ([`Database::generation`](navkit::database::Database::generation)), and
    /// what it said.  Held with the connection, not beside it, so a database
    /// opened since -- a test's fresh one, `--database` -- is never answered
    /// from another's.  The thread's, as [`shared`] is.
    static KNOWN: RefCell<Option<(u64, Rc<HashSet<String>>)>> = const { RefCell::new(None) };
}

/// Every bookmarked path, as [`key_of`] spells it.
///
/// What a panel asks of every directory row it paints, so it is read once
/// and kept until this process changes the bookmarks: a query per frame
/// would be cheap, a query per row would not.
pub fn bookmarked_paths() -> Result<Rc<HashSet<String>>, DatabaseError> {
    let generation = shared().generation();
    let kept = KNOWN.with(|known| {
        known
            .borrow()
            .as_ref()
            .filter(|(read, _)| *read == generation)
            .map(|(_, paths)| paths.clone())
    });
    if let Some(paths) = kept {
        return Ok(paths);
    }
    bookmarks()?;
    Ok(KNOWN.with(|known| known.borrow().as_ref().expect("just read").1.clone()))
}

/// What [`bookmarked_paths`] kept, dropped: the bookmarks changed.
fn forget() {
    KNOWN.with(|known| known.borrow_mut().take());
}

pub fn find_bookmark(path: &Path) -> Result<Option<Bookmark>, DatabaseError> {
    Bookmark::get(&[("path", key_of(path).into())])
}

/// `path` bookmarked, after every other; one already bookmarked stays where
/// it is.
pub fn add_bookmark(path: &Path) -> Result<Bookmark, DatabaseError> {
    let key = key_of(path);
    if let Some(existing) = Bookmark::get(&[("path", key.clone().into())])? {
        return Ok(existing);
    }
    let last = Bookmark::query().order("-seq").first()?;
    let created = Bookmark {
        path: key,
        seq: last.map_or(1, |last| last.seq + 1),
        ..Bookmark::default()
    }
    .create()?;
    forget();
    Ok(created)
}

/// `path` no longer bookmarked; false if it was not.
pub fn remove_bookmark(path: &Path) -> Result<bool, DatabaseError> {
    let removed = Bookmark::delete_where(&[("path", key_of(path).into())])? > 0;
    forget();
    Ok(removed)
}

/// Show `path` as `label` in the box, or as itself for `""`; false if it is
/// not bookmarked.
pub fn label_bookmark(path: &Path, label: &str) -> Result<bool, DatabaseError> {
    let changed = Bookmark::filter("path", key_of(path))
        .update(&[("label", label.trim().to_string().into())])?;
    Ok(changed > 0)
}

/// `path` one place earlier (`by` -1) or later (+1); false if it cannot go.
///
/// It changes places with its neighbour, the two `seq` values swapped, so the
/// gaps removing leaves behind never matter.
pub fn move_bookmark(path: &Path, by: i32) -> Result<bool, DatabaseError> {
    let rows = bookmarks()?;
    let key = key_of(path);
    let Some(index) = rows.iter().position(|row| row.path == key) else {
        return Ok(false);
    };
    let other = index as i64 + i64::from(by);
    if !(by == -1 || by == 1) || other < 0 || other >= rows.len() as i64 {
        return Ok(false);
    }
    let (mut one, mut other) = (rows[index].clone(), rows[other as usize].clone());
    shared().transaction(|| {
        // `seq` is not unique, so the swap needs no placeholder.
        std::mem::swap(&mut one.seq, &mut other.seq);
        one.save()?;
        other.save()?;
        Ok::<_, DatabaseError>(())
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::shell_words;

    #[test]
    fn words_are_split_and_unquoted_as_a_shell_does() {
        let words = |text| shell_words(text).map(|words| words.join("|"));
        assert_eq!(
            words(r#""$HOME/My Music""#).as_deref(),
            Some("$HOME/My Music")
        );
        assert_eq!(words("'a b' c").as_deref(), Some("a b|c"));
        assert_eq!(words(r#""a\"b\\c\d""#).as_deref(), Some(r#"a"b\c\d"#));
        assert_eq!(words(r"a\ b").as_deref(), Some("a b"));
        assert_eq!(words(r#"x"y"'z'"#).as_deref(), Some("xyz"));
        assert_eq!(words(r#""#).as_deref(), Some(""));
        assert_eq!(words(r#""""#).as_deref(), Some(""));
        assert_eq!(words(r#""open"#), None);
        assert_eq!(words("'open"), None);
        assert_eq!(words("end\\"), None);
    }
}
