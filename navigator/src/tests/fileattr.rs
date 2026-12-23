//! Alt+E's model: what a selection has in common, what a request changes,
//! and how deep.  Python's `tests/test_fileattr.py`.
//!
//! An [`AttrJob`] given an asker answers its questions on the worker's own
//! call, so the rules run on a temporary directory without a loop.  Python's
//! monkeypatched `os.chown` and `os.chmod` are `fileattr::hooks::CALLS`.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tempfile::TempDir;

use crate::fileattr::{
    self, AttrJob, AttrRequest, Failure, Recurse, apply_one, hooks, run, survey,
};

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn make(path: &Path, mode: u32, text: &str) -> PathBuf {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    path.to_path_buf()
}

fn set_times(path: &Path, atime: i64, mtime: i64) {
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    let times = [
        libc::timespec {
            tv_sec: atime,
            tv_nsec: 0,
        },
        libc::timespec {
            tv_sec: mtime,
            tv_nsec: 0,
        },
    ];
    // SAFETY: a NUL-terminated path and two timespecs, all ours.
    let result = unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(result, 0);
}

fn uid() -> u32 {
    // SAFETY: `getuid` cannot fail.
    unsafe { libc::getuid() }
}

fn gid() -> u32 {
    // SAFETY: `getgid` cannot fail.
    unsafe { libc::getgid() }
}

fn egid() -> u32 {
    // SAFETY: `getegid` cannot fail.
    unsafe { libc::getegid() }
}

/// `os.getgroups()`.
fn supplementary_groups() -> Vec<u32> {
    // SAFETY: `getgroups` writes at most the count it is given.
    unsafe {
        let count = libc::getgroups(0, std::ptr::null_mut());
        let mut gids = vec![0; count.max(0) as usize];
        let count = libc::getgroups(count, gids.as_mut_ptr());
        gids.truncate(count.max(0) as usize);
        gids
    }
}

fn request(sources: &[PathBuf]) -> AttrRequest {
    AttrRequest::new(sources.to_vec())
}

// -- bits ------------------------------------------------------------------------

#[test]
fn the_grid_order_is_owner_group_others_then_the_special_bits() {
    // Item 0 is the lowest bit: owner read, write; group read; others read.
    assert_eq!(fileattr::to_items(0o644), 0b000_001_001_011);
    assert_eq!(fileattr::from_items(fileattr::to_items(0o7531)), 0o7531);
    assert_eq!(fileattr::from_items(1 << 9), 0o4000);
}

#[test]
fn octal_and_symbolic_mark_what_is_mixed() {
    assert_eq!(fileattr::octal(0o644, 0), "0644");
    assert_eq!(fileattr::octal(0o644, 0o011), "06??");
    assert_eq!(fileattr::symbolic(0o755, 0), "rwxr-xr-x");
    assert_eq!(fileattr::symbolic(0o4755, 0), "rwsr-xr-x");
    assert_eq!(fileattr::symbolic(0o1644, 0), "rw-r--r-T");
    assert_eq!(fileattr::symbolic(0o644, 0o020), "rw-r?-r--");
}

#[test]
fn an_octal_mode_reads() {
    for (text, mode) in [
        ("644", 0o644),
        ("0755", 0o755),
        ("4755", 0o4755),
        ("7", 0o7),
    ] {
        assert_eq!(fileattr::parse_octal(text), Ok(mode), "{text}");
    }
}

#[test]
fn anything_else_is_refused() {
    for text in ["", "8", "07555", "rw", "0?44"] {
        assert!(fileattr::parse_octal(text).is_err(), "{text}");
    }
}

// -- the survey --------------------------------------------------------------------

#[test]
fn one_file_is_surveyed_whole() {
    let directory = TempDir::new().unwrap();
    let f = make(&directory.path().join("f"), 0o640, "hello");
    set_times(&f, 1_000_000_000, 1_000_000_000);
    let found = survey(std::slice::from_ref(&f));
    assert_eq!((found.mode, found.mixed), (0o640, 0));
    assert_eq!(
        (found.uid, found.gid),
        (Some(uid()), Some(fs::metadata(&f).unwrap().gid()))
    );
    assert_eq!(found.mtime, Some(1_000_000_000));
    assert_eq!((found.files, found.dirs), (1, 0));
    assert_eq!(found.single.unwrap().size(), 5);
}

#[test]
fn bits_the_files_disagree_on_are_mixed() {
    let directory = TempDir::new().unwrap();
    let a = make(&directory.path().join("a"), 0o644, "x");
    let b = make(&directory.path().join("b"), 0o755, "x");
    set_times(&a, 1, 1);
    let found = survey(&[a, b]);
    assert_eq!(found.mixed, 0o111);
    assert_eq!(found.mode, 0o644);
    assert!(found.mtime.is_none() && found.single.is_none());
}

#[test]
fn a_link_is_surveyed_through() {
    let directory = TempDir::new().unwrap();
    let target = make(&directory.path().join("t"), 0o600, "x");
    symlink("t", directory.path().join("l")).unwrap();
    let found = survey(&[directory.path().join("l")]);
    assert_eq!(found.mode, 0o600);
    assert_eq!(found.link_target.as_deref(), Some("t"));
    assert!(target.exists());
}

// -- owners and time ---------------------------------------------------------------

#[test]
fn owners_are_read_by_name_or_number_and_blank_is_leave_it() {
    let me = fileattr::user_name(uid());
    assert_eq!(fileattr::parse_user(&me), Ok(Some(uid())));
    assert_eq!(fileattr::parse_user(&uid().to_string()), Ok(Some(uid())));
    assert_eq!(fileattr::parse_user("  "), Ok(None));
    assert!(fileattr::parse_user("no-such-user-here").is_err());
    assert_eq!(
        fileattr::parse_group(&fileattr::group_name(gid())),
        Ok(Some(gid()))
    );
}

#[test]
fn a_user_who_is_not_root_may_give_a_file_only_to_their_own_groups() {
    if fileattr::can_chown_user() {
        // Running as root, as Python's skips.
        return;
    }
    let assignable = fileattr::assignable_groups();
    assert!(assignable.contains(&fileattr::group_name(egid())));
    let known = fileattr::groups();
    let own: Vec<String> = supplementary_groups().iter().map(u32::to_string).collect();
    for group in &assignable {
        assert!(known.contains(group) || own.contains(group), "{group}");
    }
}

/// `time.mktime((2024, 3, 5, 10, 20, 30, 0, 0, -1))`.
fn local_stamp(year: i32, month: i32, day: i32, hour: i32, minute: i32, second: i32) -> i64 {
    // SAFETY: `mktime` normalises the zeroed `tm` it is given.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = year - 1900;
        tm.tm_mon = month - 1;
        tm.tm_mday = day;
        tm.tm_hour = hour;
        tm.tm_min = minute;
        tm.tm_sec = second;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm) as i64
    }
}

#[test]
fn the_time_is_dns_date_and_time_and_blank_is_leave_it() {
    let base = local_stamp(2024, 3, 5, 10, 20, 30);
    assert_eq!(fileattr::date_text(Some(base)), "05-03-2024");
    assert_eq!(fileattr::time_text(Some(base)), "10:20:30");
    assert_eq!(fileattr::parse_mtime("", "", Some(base)), Ok(None));
    // Unchanged is leave it, so OK on an untouched dialog keeps the nanoseconds.
    assert_eq!(
        fileattr::parse_mtime("05-03-2024", "10:20:30", Some(base)),
        Ok(None)
    );
    assert_eq!(
        fileattr::parse_mtime("06-03-24", "", Some(base)),
        Ok(Some(local_stamp(2024, 3, 6, 10, 20, 30)))
    );
    assert_eq!(
        fileattr::parse_mtime("", "11:20", Some(base)),
        Ok(Some(base + 3600 - 30))
    );
}

#[test]
fn a_bad_time_is_refused_and_mixed_times_need_both_halves() {
    assert!(fileattr::parse_mtime("31-02-2024", "10:00:00", None).is_err());
    assert!(fileattr::parse_mtime("01-01-2024", "25:00", None).is_err());
    assert!(fileattr::parse_mtime("01-01-2024", "", None).is_err());
}

// -- applying ----------------------------------------------------------------------

#[test]
fn only_the_bits_named_change() {
    let directory = TempDir::new().unwrap();
    let a = make(&directory.path().join("a"), 0o644, "x");
    let b = make(&directory.path().join("b"), 0o755, "x");
    let mut asked = request(&[a.clone(), b.clone()]);
    asked.set_bits = 0o020;
    asked.clear_bits = 0o004;
    assert_eq!(run(&asked, &AttrJob::new()), [a.clone(), b.clone()]);
    assert_eq!((mode_of(&a), mode_of(&b)), (0o660, 0o771));
}

#[test]
fn the_time_is_set_and_the_access_time_kept() {
    let directory = TempDir::new().unwrap();
    let f = make(&directory.path().join("f"), 0o644, "x");
    set_times(&f, 5_000, 6_000);
    let mut asked = request(std::slice::from_ref(&f));
    asked.mtime = Some(1_000_000);
    apply_one(&f, &asked, true).unwrap();
    let metadata = fs::metadata(&f).unwrap();
    assert_eq!((metadata.atime(), metadata.mtime()), (5_000, 1_000_000));
}

#[test]
fn a_group_of_ones_own_is_given() {
    let directory = TempDir::new().unwrap();
    let f = make(&directory.path().join("f"), 0o644, "x");
    let given = supplementary_groups().last().copied().unwrap_or_else(gid);
    let mut asked = request(std::slice::from_ref(&f));
    asked.gid = Some(given);
    apply_one(&f, &asked, true).unwrap();
    assert_eq!(fs::metadata(&f).unwrap().gid(), given);
}

#[test]
fn the_owner_goes_before_the_mode() {
    let directory = TempDir::new().unwrap();
    let f = make(&directory.path().join("f"), 0o644, "x");
    hooks::CALLS.with(|calls| *calls.borrow_mut() = Some(Vec::new()));
    let mut asked = request(std::slice::from_ref(&f));
    asked.set_bits = 0o100;
    asked.gid = Some(gid() + 12345);
    apply_one(&f, &asked, true).unwrap();
    let calls = hooks::CALLS.with(|calls| calls.borrow_mut().take());
    assert_eq!(calls, Some(vec!["chown", "chmod"]));
}

/// `d/` (755) holding `f` (644), `sub/` (755) with `sub/g` (644), and
/// `link` to `outside` (644), which sits beside `d`.
fn tree() -> (TempDir, PathBuf, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = directory.path().join("d");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    make(&root.join("f"), 0o644, "x");
    fs::create_dir(root.join("sub")).unwrap();
    fs::set_permissions(root.join("sub"), fs::Permissions::from_mode(0o755)).unwrap();
    make(&root.join("sub/g"), 0o644, "x");
    let outside = make(&directory.path().join("outside"), 0o644, "x");
    symlink(&outside, root.join("link")).unwrap();
    (directory, root, outside)
}

#[test]
fn recursion_picks_what_it_touches_and_the_tagged_entry_always_changes() {
    for (recurse, f, sub, root) in [
        (Recurse::None, 0o644, 0o755, 0o775),
        (Recurse::Files, 0o664, 0o755, 0o775),
        (Recurse::Directories, 0o644, 0o775, 0o775),
        (Recurse::All, 0o664, 0o775, 0o775),
    ] {
        let (_directory, d, outside) = tree();
        let mut asked = request(std::slice::from_ref(&d));
        asked.set_bits = 0o020;
        asked.recurse = recurse;
        run(&asked, &AttrJob::new());
        assert_eq!(mode_of(&d.join("f")), f, "{recurse:?}");
        assert_eq!(mode_of(&d.join("sub/g")), f, "{recurse:?}");
        assert_eq!(mode_of(&d.join("sub")), sub, "{recurse:?}");
        assert_eq!(mode_of(&d), root, "{recurse:?}");
        // Never through a link.
        assert_eq!(mode_of(&outside), 0o644, "{recurse:?}");
    }
}

#[test]
fn a_directory_that_cannot_be_read_into_is_changed_first() {
    let (_directory, d, _) = tree();
    let sub = d.join("sub");
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o000)).unwrap();
    let mut asked = request(std::slice::from_ref(&d));
    asked.set_bits = 0o500;
    asked.recurse = Recurse::Directories;
    run(&asked, &AttrJob::new());
    let mode = mode_of(&sub);
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(mode, 0o500);
}

#[test]
fn a_failure_asks_and_skip_goes_on() {
    let directory = TempDir::new().unwrap();
    let a = directory.path().join("gone");
    let b = make(&directory.path().join("b"), 0o644, "x");
    let asked = Arc::new(Mutex::new(Vec::<Failure>::new()));
    let seen = asked.clone();
    let job = AttrJob::with_asker(Box::new(move |question| {
        seen.lock().unwrap().push(question.clone());
        true
    }));
    let mut change = request(&[a.clone(), b.clone()]);
    change.set_bits = 0o020;
    let done = run(&change, &job);
    assert_eq!(done, std::slice::from_ref(&b));
    assert_eq!(asked.lock().unwrap()[0].path, a);
    assert_eq!(mode_of(&b), 0o664);
}

#[test]
fn cancel_stops() {
    let directory = TempDir::new().unwrap();
    let a = directory.path().join("gone");
    let b = make(&directory.path().join("b"), 0o644, "x");
    let mut change = request(&[a, b.clone()]);
    change.set_bits = 0o020;
    let done = run(&change, &AttrJob::with_asker(Box::new(|_| false)));
    assert!(done.is_empty());
    assert_eq!(mode_of(&b), 0o644);
}

#[test]
fn a_request_with_nothing_in_it_says_so() {
    let directory = TempDir::new().unwrap();
    let here = [directory.path().to_path_buf()];
    assert!(request(&here).changes_nothing());
    let mut clearing = request(&here);
    clearing.clear_bits = 0o002;
    assert!(!clearing.changes_nothing());
}

/// Beyond Python's: clearing a bit, which a link's own `777` would let
/// through to a `chmod` -- and `chmod` follows a link -- still leaves what
/// it points at alone.
#[test]
fn clearing_a_bit_under_a_recursion_never_reaches_through_a_link() {
    let (_directory, d, outside) = tree();
    let mut asked = request(std::slice::from_ref(&d));
    asked.clear_bits = 0o004;
    asked.recurse = Recurse::All;
    run(&asked, &AttrJob::new());
    assert_eq!(mode_of(&d.join("f")), 0o640);
    assert_eq!(mode_of(&outside), 0o644);
}
