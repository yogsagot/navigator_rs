//! Ctrl+L's information panel: DOS Navigator's `TDiskInfo` and `ReadDiskInfo`
//! (`DISKINFO.PAS`; Python's `navigator/diskinfo.py`).
//!
//! What it says about the active panel's directory, line by line, each one a
//! box in *Information Panel Setup* (`DriveInfoData`): the directory, its
//! totals, the file system's size, free space and label, three lines of
//! memory, and the directory's information file below a rule.  `~` marks what
//! DN drew highlighted, as its resource strings marked it.
//!
//! Read for POSIX: a *drive* is the file system the directory is on, named by
//! where it is mounted; its *label* is the one `/dev/disk/by-label` gives its
//! device, else the device and the file system's type.  DN's *conventional
//! memory*, *memory for user* and *memory for Navigator* are the machine's
//! memory, what is available to programs (`MemAvailable`) and what Navigator
//! holds (its resident set).  The information file is `DirInfo`, else
//! `File_ID.DIZ`, as DN looked for them -- any case.  The totals count what
//! the panel lists, `..` aside, files and directories alike as `CountDirLen`
//! counted them, the bytes being the files'.

use std::collections::HashMap;
use std::ffi::CString;
use std::io::{BufRead, BufReader};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::settings::DriveInfoData;
use crate::viewer::group_digits;
use crate::widgets::manager::panel::panel::DirEntry;

/// DN's `sDirInfo` and `sFileID`, in the order it looked for them.
pub const INFO_FILES: [&str; 2] = ["DirInfo", "File_ID.DIZ"];

/// How much of an information file is shown (DN's `Count < 100`).
pub const INFO_LINES: usize = 100;

/// What a read of the disk and the machine found, on a thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskFacts {
    pub total: Option<u64>,
    pub free: Option<u64>,
    pub mount: String,
    pub device: String,
    pub fs_type: String,
    pub label: String,
    pub memory_total: Option<u64>,
    pub memory_available: Option<u64>,
    pub memory_navigator: Option<u64>,
    pub info_name: String,
    pub info_lines: Vec<String>,
}

/// `(mount point, device, type)` of the longest mount holding `path`.
pub fn mount_of(path: &Path, mounts: &str) -> (String, String, String) {
    let mut best = ("/".to_string(), String::new(), String::new());
    let target = path.to_string_lossy();
    for line in mounts.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let point = parts[1].replace("\\040", " ");
        let inside =
            target == point || target.starts_with(&format!("{}/", point.trim_end_matches('/')));
        if inside && point.chars().count() >= best.0.chars().count() {
            best = (point, parts[0].to_string(), parts[2].to_string());
        }
    }
    best
}

/// The label `labels` (`/dev/disk/by-label`) gives `device`, or nothing.
pub fn label_of(device: &str, labels: &Path) -> String {
    let resolved = std::fs::canonicalize(device).unwrap_or_else(|_| PathBuf::from(device));
    let Ok(entries) = std::fs::read_dir(labels) else {
        return String::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let target = std::fs::canonicalize(&path).unwrap_or(path);
        if target == resolved {
            return entry.file_name().to_string_lossy().replace("\\x20", " ");
        }
    }
    String::new()
}

/// `(MemTotal, MemAvailable)` in bytes, from `/proc/meminfo`'s text.
pub fn meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let mut values: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        let (name, rest) = line.split_once(':').unwrap_or((line, ""));
        if let Some(word) = rest.split_whitespace().next()
            && !word.is_empty()
            && word.chars().all(|c| c.is_ascii_digit())
            && let Ok(number) = word.parse::<u64>()
        {
            values.insert(name, number * 1024);
        }
    }
    (
        values.get("MemTotal").copied(),
        values.get("MemAvailable").copied(),
    )
}

/// The resident set of this process, in bytes.
fn resident() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    // SAFETY: `sysconf` reads a constant of the system.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some(pages * u64::try_from(page).ok()?)
}

/// `(total, free)` bytes of the file system holding `directory`: Python's
/// `shutil.disk_usage`, whose free is what an unprivileged user may take.
fn disk_usage(directory: &Path) -> Option<(u64, u64)> {
    let path = CString::new(directory.as_os_str().as_bytes()).ok()?;
    // SAFETY: an all-zero `statvfs` is a valid value for the call to fill.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a valid C string and `stat` a valid out-pointer.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let fragment = stat.f_frsize as u64;
    Some((
        stat.f_blocks as u64 * fragment,
        stat.f_bavail as u64 * fragment,
    ))
}

/// The lines of one text file read as Python's text mode reads them:
/// `\n`, `\r\n` and `\r` all end a line, an undecodable byte is U+FFFD, and
/// no more than [`INFO_LINES`].
fn read_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let mut reader = BufReader::new(std::fs::File::open(path)?);
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut after_cr = false;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            break;
        }
        let length = buffer.len();
        let mut used = 0;
        for &byte in buffer {
            used += 1;
            if after_cr {
                after_cr = false;
                if byte == b'\n' {
                    continue;
                }
            }
            match byte {
                b'\n' | b'\r' => {
                    lines.push(String::from_utf8_lossy(&line).into_owned());
                    line.clear();
                    after_cr = byte == b'\r';
                    if lines.len() == INFO_LINES {
                        return Ok(lines);
                    }
                }
                _ => line.push(byte),
            }
        }
        reader.consume(used.min(length));
    }
    if !line.is_empty() {
        lines.push(String::from_utf8_lossy(&line).into_owned());
    }
    Ok(lines)
}

/// The directory's information file: its name as DN spelled it, and its
/// first lines.
pub fn info_file(directory: &Path) -> (String, Vec<String>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return (String::new(), Vec::new());
    };
    let names: HashMap<String, String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .map(|name| (name.to_lowercase(), name))
        .collect();
    for wanted in INFO_FILES {
        let Some(found) = names.get(&wanted.to_lowercase()) else {
            continue;
        };
        match read_lines(&directory.join(found)) {
            Ok(lines) => return (wanted.to_string(), lines),
            Err(_) => continue,
        }
    }
    (String::new(), Vec::new())
}

/// Where [`gather`] reads the mounts and the memory: a test points them
/// elsewhere, as Python's keywords do.
pub struct Sources {
    pub mounts: PathBuf,
    pub meminfo: PathBuf,
    pub labels: PathBuf,
}

impl Default for Sources {
    fn default() -> Sources {
        Sources {
            mounts: PathBuf::from("/proc/self/mounts"),
            meminfo: PathBuf::from("/proc/meminfo"),
            labels: PathBuf::from("/dev/disk/by-label"),
        }
    }
}

/// Everything the panel shows that is not the listing's: a thread runs it.
pub fn gather(directory: &Path, sources: &Sources) -> DiskFacts {
    let mut facts = DiskFacts::default();
    if let Some((total, free)) = disk_usage(directory) {
        facts.total = Some(total);
        facts.free = Some(free);
    }
    let text = std::fs::read(&sources.mounts)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let resolved = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    (facts.mount, facts.device, facts.fs_type) = mount_of(&resolved, &text);
    if facts.device.starts_with("/dev/") {
        facts.label = label_of(&facts.device, &sources.labels);
    }
    if let Ok(text) = std::fs::read_to_string(&sources.meminfo) {
        (facts.memory_total, facts.memory_available) = meminfo(&text);
    }
    facts.memory_navigator = resident();
    (facts.info_name, facts.info_lines) = info_file(directory);
    facts
}

fn count(number: u64, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        group_digits(number as i64),
        if number == 1 { one } else { many }
    )
}

/// What a line of the panel says, and whether it is centred.  A line that
/// begins with NUL is the information file's rule, named by the rest.
pub type Line = (String, bool);

/// The panel's lines as `TDiskInfo.Draw` laid them out: `shows` is the
/// `drive_info` section, read box by box.
pub fn lines(
    directory: &Path,
    entries: &[DirEntry],
    facts: Option<&DiskFacts>,
    shows: &DriveInfoData,
) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let centred = |text: String| (text, true);
    let (title, totals) = (shows.directory_title.get(), shows.totals.get());
    if title || totals {
        if title {
            out.push(centred("Current directory:".into()));
            out.push(centred(format!("~{}~", directory.display())));
        }
        if totals {
            let listed: Vec<&DirEntry> =
                entries.iter().filter(|entry| entry.name != "..").collect();
            if listed.is_empty() {
                out.push(centred("No files in this directory".into()));
            } else {
                let size: u64 = listed
                    .iter()
                    .filter(|entry| !entry.is_dir)
                    .map(|entry| entry.size)
                    .sum();
                let files = count(listed.len() as u64, "file", "files");
                let bytes = count(size, "byte", "bytes");
                let (number, word) = files.split_once(' ').expect("a count and a word");
                let (bytes_number, bytes_word) = bytes.split_once(' ').expect("a count and a word");
                out.push(centred(format!(
                    "~{number}~ {word} with ~{bytes_number}~ {bytes_word}"
                )));
            }
        }
        out.push(centred(String::new()));
    }
    let (size, free, label) = (
        shows.volume_size.get(),
        shows.volume_free.get(),
        shows.volume_label.get(),
    );
    if let Some(facts) = facts
        && (size || free || label)
    {
        if size && let Some(total) = facts.total {
            out.push(centred(format!(
                "~{}~ total bytes on ~{}~",
                group_digits(total as i64),
                facts.mount
            )));
        }
        if free && let Some(free) = facts.free {
            out.push(centred(format!(
                "~{}~ free bytes on ~{}~",
                group_digits(free as i64),
                facts.mount
            )));
        }
        if label && !facts.mount.is_empty() {
            if !facts.label.is_empty() {
                out.push(centred(format!(
                    "Volume label on ~{}: {}~",
                    facts.mount, facts.label
                )));
            } else if !facts.device.is_empty() {
                let kind = if facts.fs_type.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", facts.fs_type)
                };
                out.push(centred(format!("~{}{kind}~", facts.device)));
            }
        }
        out.push(centred(String::new()));
    }
    if let Some(facts) = facts {
        if shows.total_memory.get()
            && let Some(total) = facts.memory_total
        {
            out.push(centred(format!(
                "~{}~K bytes total memory",
                group_digits((total >> 10) as i64)
            )));
        }
        if shows.user_memory.get()
            && let Some(available) = facts.memory_available
        {
            out.push(centred(format!(
                "~{}~ bytes memory for user",
                group_digits(available as i64)
            )));
        }
        if shows.navigator_memory.get()
            && let Some(resident) = facts.memory_navigator
        {
            out.push(centred(format!(
                "~{}~ bytes memory for Navigator",
                group_digits(resident as i64)
            )));
        }
        if !out.is_empty() && shows.information_file.get() && !facts.info_lines.is_empty() {
            // The rule, drawn by the panel.
            out.push(centred(format!("\0{}", facts.info_name)));
            out.extend(facts.info_lines.iter().map(|text| (text.clone(), false)));
        }
    }
    while out.last().is_some_and(|(text, _)| text.is_empty()) {
        out.pop();
    }
    out
}
