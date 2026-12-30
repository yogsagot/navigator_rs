//! Ctrl+L: DOS Navigator's information panel (`TDiskInfo`, `ReadDiskInfo`) --
//! Python's `test_info_panel.py`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::Surface;
use navkit::screen::ScreenBuffer;
use navkit::style::DEFAULT_STYLE;
use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::Dialog;
use tempfile::TempDir;

use super::{quiet_navigator, the_manager};
use crate::diskinfo::{DiskFacts, Sources, gather, info_file, lines, meminfo, mount_of};
use crate::settings::{self, Section};
use crate::widgets::manager::info_panel::InfoPanel;
use crate::widgets::manager::panel::{DirEntry, Panel};
use crate::widgets::setup::drive_info_dialog::DriveInfoDialog;
use crate::widgets::shell::commands::DriveInfoSetup;

const MOUNTS: &str = "\
/dev/sda2 / ext4 rw 0 0
/dev/sdb1 /mnt/usb vfat rw 0 0
/dev/sdc1 /mnt/usb\\040disk exfat rw 0 0
";

fn mount(path: &str) -> (String, String, String) {
    mount_of(Path::new(path), MOUNTS)
}

fn strings(a: &str, b: &str, c: &str) -> (String, String, String) {
    (a.to_string(), b.to_string(), c.to_string())
}

#[test]
fn the_file_system_is_the_longest_mount_holding_the_directory() {
    assert_eq!(mount("/home/me"), strings("/", "/dev/sda2", "ext4"));
    assert_eq!(
        mount("/mnt/usb/photos"),
        strings("/mnt/usb", "/dev/sdb1", "vfat")
    );
    assert_eq!(
        mount("/mnt/usb disk"),
        strings("/mnt/usb disk", "/dev/sdc1", "exfat")
    );
    assert_eq!(mount("/mnt/usbx").0, "/");
}

#[test]
fn a_mount_table_line_too_short_is_passed_over_and_the_last_equal_one_wins() {
    // Beyond Python's tests: mutations showed both uncaught.
    let table = "/dev/a /mnt\n/dev/b /mnt ext4 rw\n/dev/c /mnt xfs rw\n";
    assert_eq!(
        mount_of(Path::new("/mnt/x"), table),
        strings("/mnt", "/dev/c", "xfs")
    );
    assert_eq!(mount_of(Path::new("/"), "").0, "/");
    // A mount point with a trailing slash still holds what is under it.
    assert_eq!(mount_of(Path::new("/srv/x"), "d /srv/ t\n").0, "/srv/");
}

#[test]
fn memory_and_the_information_file() {
    assert_eq!(
        meminfo("MemTotal: 2048 kB\nMemAvailable: 1024 kB\n"),
        (Some(2048 * 1024), Some(1024 * 1024))
    );
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    fs::write(root.join("file_id.diz"), "diz").unwrap();
    assert_eq!(
        info_file(root),
        ("File_ID.DIZ".to_string(), vec!["diz".to_string()])
    );
    fs::write(root.join("DIRINFO"), "one\ntwo\n").unwrap();
    assert_eq!(
        info_file(root),
        (
            "DirInfo".to_string(),
            vec!["one".to_string(), "two".to_string()]
        )
    );
}

#[test]
fn meminfo_reads_only_a_number_and_an_information_file_as_text() {
    // Beyond Python's tests: mutations showed these uncaught.
    assert_eq!(meminfo("MemTotal: x kB\nMemAvailable:\n"), (None, None));
    assert_eq!(meminfo("MemAvailable: 3 kB"), (None, Some(3072)));
    // Python's `isdigit`: no sign, which Rust's `parse` would take.
    assert_eq!(meminfo("MemTotal: +5 kB"), (None, None));
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    assert_eq!(info_file(root), (String::new(), Vec::new()));
    assert_eq!(
        info_file(&root.join("missing")),
        (String::new(), Vec::new())
    );
    // Every line ending, an undecodable byte, and no more than a hundred lines.
    let mut text = b"a\r\nb\rc\xff\n".to_vec();
    for number in 0..200 {
        text.extend(format!("{number}\n").bytes());
    }
    fs::write(root.join("dirinfo"), text).unwrap();
    let (name, read) = info_file(root);
    assert_eq!(name, "DirInfo");
    assert_eq!(read[..3], ["a", "b", "c\u{fffd}"]);
    assert_eq!(read.len(), crate::diskinfo::INFO_LINES);
    // A last line without its break.
    fs::write(root.join("dirinfo"), "x\ny").unwrap();
    assert_eq!(info_file(root).1, ["x", "y"]);
    // A directory under the name is passed over for the next name.
    fs::remove_file(root.join("dirinfo")).unwrap();
    fs::create_dir(root.join("DirInfo")).unwrap();
    fs::write(root.join("File_ID.diz"), "z").unwrap();
    assert_eq!(
        info_file(root),
        ("File_ID.DIZ".to_string(), vec!["z".to_string()])
    );
}

#[test]
fn gather_reads_a_directory() {
    let directory = TempDir::new().unwrap();
    let sources = Sources {
        meminfo: directory.path().join("missing"),
        ..Sources::default()
    };
    let facts = gather(directory.path(), &sources);
    assert!(facts.total.is_some_and(|total| total > 0));
    assert!(facts.free.is_some() && facts.memory_total.is_none());
}

#[test]
fn gather_reads_the_mounts_labels_and_memory_it_is_pointed_at() {
    // Beyond Python's tests: mutations showed these uncaught.
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let labels = root.join("labels");
    fs::create_dir(&labels).unwrap();
    let device = root.join("device");
    fs::write(&device, "").unwrap();
    std::os::unix::fs::symlink(&device, labels.join("MY\\x20DISK")).unwrap();
    fs::write(
        root.join("mounts"),
        format!("/dev/sdz9 {} ext4 rw 0 0\n", root.display()),
    )
    .unwrap();
    fs::write(root.join("meminfo"), "MemTotal: 8 kB\nMemAvailable: 4 kB\n").unwrap();
    fs::write(root.join("DirInfo"), "hello").unwrap();
    let sources = Sources {
        mounts: root.join("mounts"),
        meminfo: root.join("meminfo"),
        labels: labels.clone(),
    };
    let facts = gather(&root, &sources);
    assert_eq!(
        (
            facts.mount.as_str(),
            facts.device.as_str(),
            facts.fs_type.as_str()
        ),
        (root.to_str().unwrap(), "/dev/sdz9", "ext4")
    );
    // `/dev/sdz9` is no link of the labels directory's.
    assert_eq!(facts.label, "");
    assert_eq!(
        (facts.memory_total, facts.memory_available),
        (Some(8192), Some(4096))
    );
    assert!(facts.memory_navigator.is_some_and(|resident| resident > 0));
    assert_eq!(
        (facts.info_name.as_str(), facts.info_lines.len()),
        ("DirInfo", 1)
    );
    assert_eq!(
        crate::diskinfo::label_of(device.to_str().unwrap(), &labels),
        "MY DISK"
    );
    assert_eq!(crate::diskinfo::label_of("/nowhere", &labels), "");
    // A device outside /dev is never looked up, though a label names it.
    fs::write(
        root.join("mounts"),
        format!("{} {} ext4 rw 0 0\n", device.display(), root.display()),
    )
    .unwrap();
    assert_eq!(gather(&root, &sources).label, "");
    assert_eq!(
        crate::diskinfo::label_of(device.to_str().unwrap(), &root.join("x")),
        ""
    );
}

fn entry(name: &str, is_dir: bool, size: u64) -> DirEntry {
    DirEntry {
        name: name.to_string(),
        is_dir,
        size,
        ..DirEntry::default()
    }
}

fn entries() -> Vec<DirEntry> {
    vec![
        entry("..", true, 0),
        entry("sub", true, 4096),
        entry("a", false, 1000),
        entry("b", false, 234),
    ]
}

fn facts() -> DiskFacts {
    DiskFacts {
        total: Some(5000),
        free: Some(1000),
        mount: "/mnt/usb".into(),
        device: "/dev/sdb1".into(),
        fs_type: "vfat".into(),
        memory_total: Some(4096 * 1024),
        memory_available: Some(2048),
        memory_navigator: Some(512),
        info_name: "DirInfo".into(),
        info_lines: vec!["Hello".into(), "there".into()],
        ..DiskFacts::default()
    }
}

fn line(text: &str, centred: bool) -> (String, bool) {
    (text.to_string(), centred)
}

#[test]
fn the_lines_are_dns_each_behind_its_box() {
    let shows = settings::shared().drive_info;
    assert_eq!(
        lines(Path::new("/mnt/usb"), &entries(), Some(&facts()), &shows),
        [
            line("Current directory:", true),
            line("~/mnt/usb~", true),
            line("~3~ files with ~1,234~ bytes", true),
            line("", true),
            line("~5,000~ total bytes on ~/mnt/usb~", true),
            line("~1,000~ free bytes on ~/mnt/usb~", true),
            line("~/dev/sdb1 (vfat)~", true),
            line("", true),
            line("~4,096~K bytes total memory", true),
            line("~2,048~ bytes memory for user", true),
            line("~512~ bytes memory for Navigator", true),
            line("\0DirInfo", true),
            line("Hello", false),
            line("there", false),
        ]
    );
    for field in [
        shows.directory_title,
        shows.volume_label,
        shows.navigator_memory,
        shows.information_file,
    ] {
        field.set(false);
    }
    let text: Vec<String> = lines(Path::new("/x"), &entries()[..1], Some(&facts()), &shows)
        .into_iter()
        .map(|(text, _)| text)
        .collect();
    assert_eq!(text[0], "No files in this directory");
    assert!(
        !text
            .iter()
            .any(|text| text == "~/dev/sdb1 (vfat)~" || text == "\0DirInfo")
    );
    assert_eq!(text.last().unwrap(), "~2,048~ bytes memory for user");
    shows.volume_label.set(true);
    let labelled = DiskFacts {
        mount: "/".into(),
        device: "/dev/sda2".into(),
        label: "ROOT".into(),
        ..DiskFacts::default()
    };
    assert!(
        lines(Path::new("/"), &[], Some(&labelled), &shows)
            .contains(&line("Volume label on ~/: ROOT~", true))
    );
}

#[test]
fn the_lines_without_facts_or_boxes() {
    // Beyond Python's tests: mutations showed these uncaught.
    let shows = settings::shared().drive_info;
    // Before the first read: the directory and its totals only.
    let early = lines(Path::new("/d"), &entries()[..3], None, &shows);
    assert_eq!(
        early,
        [
            line("Current directory:", true),
            line("~/d~", true),
            line("~2~ files with ~1,000~ bytes", true),
        ]
    );
    let one_byte = vec![entry("a", false, 1)];
    assert_eq!(
        lines(Path::new("/d"), &one_byte, None, &shows)[2].0,
        "~1~ file with ~1~ byte"
    );
    // Totals alone, with no title: still a blank line after, dropped at the end.
    shows.directory_title.set(false);
    assert_eq!(
        lines(Path::new("/d"), &[], None, &shows),
        [line("No files in this directory", true)]
    );
    shows.totals.set(false);
    let volume_only = lines(Path::new("/d"), &[], Some(&facts()), &shows);
    assert_eq!(volume_only[0].0, "~5,000~ total bytes on ~/mnt/usb~");
    // A device with no type, no mount, no device.
    let bare = DiskFacts {
        mount: "/".into(),
        device: "/dev/x".into(),
        ..DiskFacts::default()
    };
    assert!(lines(Path::new("/"), &[], Some(&bare), &shows).contains(&line("~/dev/x~", true)));
    let unmounted = DiskFacts {
        device: "/dev/x".into(),
        ..DiskFacts::default()
    };
    let nameless = DiskFacts {
        mount: "/".into(),
        ..DiskFacts::default()
    };
    for blank in [unmounted, nameless] {
        assert_eq!(lines(Path::new("/"), &[], Some(&blank), &shows), []);
    }
    // Only the information file: nothing above it, so no rule and no file.
    for field in [
        shows.volume_size,
        shows.volume_free,
        shows.volume_label,
        shows.total_memory,
        shows.user_memory,
        shows.navigator_memory,
    ] {
        field.set(false);
    }
    assert_eq!(
        lines(Path::new("/"), &entries(), Some(&facts()), &shows),
        []
    );
    // Each volume box alone.
    shows.volume_free.set(true);
    assert_eq!(
        lines(Path::new("/"), &[], Some(&facts()), &shows)[0].0,
        "~1,000~ free bytes on ~/mnt/usb~"
    );
    shows.volume_free.set(false);
    shows.volume_label.set(true);
    assert_eq!(
        lines(Path::new("/"), &[], Some(&facts()), &shows)[0],
        line("~/dev/sdb1 (vfat)~", true)
    );
    // With no volume box, no blank line before the memory.
    shows.volume_label.set(false);
    shows.total_memory.set(true);
    assert_eq!(
        lines(Path::new("/"), &[], Some(&facts()), &shows)[0].0,
        "~4,096~K bytes total memory"
    );
}

fn place() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("a.txt"), "x".repeat(100)).unwrap();
    fs::write(root.join("sub").join("DirInfo"), "inside").unwrap();
    (directory, root)
}

fn info(tree: &Tree) -> &InfoPanel {
    tree.get::<InfoPanel>(the_manager(tree).info).unwrap()
}

fn described(tree: &Tree) -> Vec<String> {
    info(tree)
        .lines()
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

fn ctrl_l() -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new("l")
    }
    .into()
}

fn record<T: Send + 'static>(
    seen: &Arc<Mutex<Vec<T>>>,
    look: impl FnOnce(&Tree) -> T + Send + 'static,
) -> Action {
    let seen = seen.clone();
    Action::call(move |context| {
        let value = look(&context.tree);
        seen.lock().unwrap().push(value);
    })
}

fn enter_sub() -> Action {
    Action::call(|context| {
        let tree = &context.tree;
        let panel = tree.get::<Panel>(the_manager(tree).left).unwrap();
        let index = panel
            .entries()
            .iter()
            .position(|e| e.name == "sub")
            .unwrap();
        panel.cursor.set(index as i32);
        panel.enter();
    })
}

#[test]
fn ctrl_l_puts_the_information_in_the_passive_panels_place_and_it_follows() {
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let first = Arc::new(Mutex::new(Vec::new()));
    let second = Arc::new(Mutex::new(Vec::new()));
    let after = Arc::new(Mutex::new(Vec::new()));
    let hidden = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            record(&hidden, |tree| {
                tree.geometry(the_manager(tree).info)
                    .visible
                    .get_untracked()
            }),
            ctrl_l(),
            Action::until(|context| info(&context.tree).facts.get_untracked().is_some()),
            record(&first, |tree| {
                let manager = the_manager(tree);
                (
                    described(tree),
                    manager.replaced.get_untracked() == Some(manager.right),
                    tree.focused() == Some(manager.left),
                )
            }),
            enter_sub(),
            Action::until(|context| described(&context.tree).contains(&"inside".to_string())),
            record(&second, described),
            ctrl_l(),
            Action::call(|_| {}),
            record(&after, |tree| {
                let manager = the_manager(tree);
                (
                    tree.geometry(manager.info).visible.get_untracked(),
                    tree.geometry(manager.right).visible.get_untracked(),
                )
            }),
        ],
    )
    .unwrap();
    assert!(!hidden.lock().unwrap()[0]);
    let (first, replaced, focused) = first.lock().unwrap().remove(0);
    assert!(replaced && focused);
    assert_eq!(first[1], format!("~{}~", root.display()));
    assert!(first.contains(&"~2~ files with ~100~ bytes".to_string()));
    let second = second.lock().unwrap().remove(0);
    assert_eq!(second[1], format!("~{}~", root.join("sub").display()));
    assert_eq!(second.last().unwrap(), "inside");
    assert_eq!(after.lock().unwrap()[0], (false, true));
}

#[test]
fn a_re_read_reads_the_disk_again() {
    // Beyond Python's tests: mutations showed both uncaught.
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let file = root.join("DirInfo");
    run_app(
        &mut app,
        vec![
            ctrl_l(),
            Action::until(|context| info(&context.tree).facts.get_untracked().is_some()),
            Action::now(move || fs::write(&file, "fresh").unwrap()),
            KeyEvent {
                ctrl: true,
                ..KeyEvent::new("r")
            }
            .into(),
            Action::until(|context| described(&context.tree).contains(&"fresh".to_string())),
            record(&seen, described),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0].last().unwrap(), "fresh");
}

#[test]
fn a_find_listing_in_the_active_panel_is_not_described() {
    // Beyond Python's tests: a mutation showed it uncaught.
    let (_directory, root) = place();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let origin = root.clone();
    run_app(
        &mut app,
        vec![
            ctrl_l(),
            Action::until(|context| info(&context.tree).facts.get_untracked().is_some()),
            Action::call(move |context| {
                let tree = &context.tree;
                let panel = tree.get::<Panel>(the_manager(tree).left).unwrap();
                panel.show_found(crate::filefind::Found::new(crate::filefind::FindListing {
                    title: "Find:".into(),
                    origin,
                    entries: vec![
                        entry("x", false, 7),
                        entry("y", false, 8),
                        entry("z", false, 9),
                    ],
                    live: true,
                    return_to: None,
                }));
            }),
            Action::call(|_| {}),
            Action::call(|_| {}),
            record(&seen, described),
        ],
    )
    .unwrap();
    assert!(seen.lock().unwrap()[0].contains(&"~2~ files with ~100~ bytes".to_string()));
}

#[test]
fn ctrl_l_paints_the_lines_highlighted_and_the_rule() {
    // Beyond Python's tests: what reaches the screen.
    let (_directory, root) = place();
    fs::write(root.join("DirInfo"), "note").unwrap();
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let shown = seen.clone();
    run_app(
        &mut app,
        vec![
            ctrl_l(),
            Action::until(|context| info(&context.tree).facts.get_untracked().is_some()),
            Action::call(move |context| {
                let mut buffer = ScreenBuffer::new(80, 24, DEFAULT_STYLE);
                let tree = &mut context.tree;
                let root = tree.root().unwrap();
                tree.layout(root, 80, 24);
                navkit::testing::settle();
                tree.render_tree(root, &mut buffer);
                let info = the_manager(tree).info;
                let frame = tree.frame(info);
                let (x, y) = tree.offset(info);
                let offset = (x + frame.x, y + frame.y);
                let rows: Vec<(String, Vec<bool>)> = (0..24)
                    .map(|y| {
                        let text = super::row_of(&buffer, y);
                        let bold = (0..80).map(|x| buffer.get(x, y).style.bold).collect();
                        (text, bold)
                    })
                    .collect();
                shown.lock().unwrap().push((rows, frame, offset));
            }),
        ],
    )
    .unwrap();
    let (rows, frame, (left, top)) = seen.lock().unwrap().remove(0);
    let inside = |y: i32| -> String {
        rows[(top + y) as usize]
            .0
            .chars()
            .skip(left as usize)
            .take(frame.width as usize)
            .collect()
    };
    assert!(inside(0).contains(" Information "));
    assert!(inside(1).contains("Current directory:"));
    let directory = root.display().to_string();
    let row = inside(2);
    let at = row.find(&directory).unwrap();
    // The directory is centred and highlighted, the line before it is not.
    let column = left as usize + row[..at].chars().count();
    assert!(rows[(top + 2) as usize].1[column]);
    assert!(!rows[(top + 1) as usize].1[column]);
    let rule = (0..frame.height)
        .map(inside)
        .find(|row| row.contains(" DirInfo "))
        .unwrap();
    assert!(rule.contains("─ DirInfo ─"), "{rule:?}");
    // The file's own line starts at the left, inside the frame.
    assert!(
        (0..frame.height).map(inside).any(|row| row
            .chars()
            .skip(1)
            .collect::<String>()
            .starts_with("note"))
    );
}

#[test]
fn information_panel_setup_saves_its_boxes() {
    let (directory, root) = place();
    let config = directory.path().join("config").join("navigator");
    settings::hooks::CONFIG_DIR.with(|cell| *cell.borrow_mut() = Some(config.clone()));
    let mut app = quiet_navigator(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            Action::call(|context| {
                let tree = &mut context.tree;
                let origin = tree.origin().unwrap();
                tree.emit_soon(origin, DriveInfoSetup);
            }),
            Action::call(|_| {}),
            record(&seen, |tree| {
                let id = tree.modal().unwrap();
                let title = tree
                    .find::<Dialog>(id)
                    .unwrap()
                    .modal()
                    .title
                    .get_untracked();
                let dialog = tree.get::<DriveInfoDialog>(id).unwrap();
                let value = tree.find::<CheckBoxes>(dialog.options).unwrap().value;
                // Directory Title.
                value.set(value.get_untracked() & !1);
                title
            }),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    settings::hooks::CONFIG_DIR.with(|cell| *cell.borrow_mut() = None);
    assert_eq!(seen.lock().unwrap()[0], "Information Panel Setup");
    let drive_info = settings::shared().drive_info;
    assert!(!drive_info.directory_title.get() && drive_info.totals.get());
    assert_eq!(
        drive_info.to_bits(crate::settings::DriveInfoData::OPTIONS),
        0b1_1111_1110
    );
    let text = fs::read_to_string(config.join("navigator.ini")).unwrap();
    assert!(text.contains("directory_title = no"));
}
