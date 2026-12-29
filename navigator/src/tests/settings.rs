//! `navigator.ini`: where it lives, how it reads and writes, and the setup
//! dialogs over it.  Python's `tests/test_settings.py`.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use navkit::KeyEvent;
use navkit::application::{AppContext, Application};
use navkit::commands::Command;
use navkit::testing::{Action, FakeTerminal, run_app, run_app_settling};
use navml::widgets::dialog::check_boxes::CheckBoxes;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::masked_field::MaskedField;
use tempfile::TempDir;

use super::copy_dialog::cursor_on;
use crate::Navigator;
use crate::scheme::default_scheme;
use crate::settings::{
    self, ConfirmsData, DATABASE_NAME, FILE_NAME, InterfaceData, Section, Settings, Value,
    config_dir_from, config_path, database_path, from_bits, hooks, state_dir_from,
};
use crate::widgets::Manager;
use crate::widgets::Shell;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::file_editor::FileEditor;
use crate::widgets::manager::panel::Panel;
use crate::widgets::setup::editor_defaults_dialog::EditorDefaultsDialog;
use crate::widgets::setup::fm_setup_dialog::FMSetupDialog;
use crate::widgets::setup::interface_dialog::InterfaceDialog;
use crate::widgets::shell::command_line::CommandLine;
use crate::widgets::shell::commands::{
    EditorDefaults, FileManagerSetup, InterfaceSetup, SetupConfirmation,
};
use crate::widgets::viewer::file_viewer::{FileViewer, ViewMode};
use crate::widgets::viewer::file_window::FileWindow;
use crate::{dim_modal, is_dos_palette, load_settings, open_database, parse_arguments};
use navkit::WidgetId;
use navml::widgets::dialog::field::Field;

/// Point [`settings::config_dir`] into `directory` until dropped, as
/// Python's conftest points `XDG_CONFIG_HOME` into the test's own.
fn config_in(directory: &Path) -> impl Drop + use<> {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            hooks::CONFIG_DIR.with(|cell| *cell.borrow_mut() = None);
        }
    }
    let directory = directory.join("config").join("navigator");
    hooks::CONFIG_DIR.with(|cell| *cell.borrow_mut() = Some(directory));
    Restore
}

fn navigator_in(path: &Path) -> Application<Navigator> {
    let app = Navigator::application(path.to_path_buf(), path.to_path_buf(), default_scheme())
        .unwrap()
        .with_terminal(FakeTerminal::new(80, 24));
    let tree = &app.context.tree;
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    tree.get::<crate::widgets::shell::console::Console>(shell.console)
        .unwrap()
        .is_quiet
        .set(true);
    app
}

/// Run `command` from wherever a key would, as Python spawns `run_command`.
fn run_command(command: impl Command + Clone + Send + 'static) -> Action {
    Action::call(move |context| {
        let tree = &mut context.tree;
        let origin = tree.origin().unwrap();
        tree.emit_soon(origin, command.clone());
    })
}

fn modal_id(context: &AppContext) -> navkit::WidgetId {
    context.tree.modal().expect("a dialog")
}

// -- the file -------------------------------------------------------------------

#[test]
fn the_file_lives_under_xdg_config_home() {
    let base = Path::new("/somewhere");
    let directory = config_dir_from(Some(OsStr::new("/somewhere")), Path::new("/home/me"));
    assert_eq!(
        directory.join(FILE_NAME),
        base.join("navigator/navigator.ini")
    );
}

#[test]
fn without_xdg_config_home_it_is_dot_config() {
    let home = Path::new("/home/me");
    assert_eq!(
        config_dir_from(None, home).join(FILE_NAME),
        home.join(".config/navigator/navigator.ini")
    );
}

#[test]
fn a_relative_xdg_config_home_is_ignored() {
    let home = Path::new("/home/me");
    assert_eq!(
        config_dir_from(Some(OsStr::new("relative")), home),
        home.join(".config/navigator")
    );
}

/// Beyond Python's (it adds no test for the database's place): the XDG
/// state directory, by the config directory's rule.
#[test]
fn the_database_lives_under_xdg_state_home() {
    let home = Path::new("/home/me");
    assert_eq!(
        state_dir_from(Some(OsStr::new("/state")), home).join(DATABASE_NAME),
        Path::new("/state/navigator/navigator.db")
    );
    assert_eq!(
        state_dir_from(None, home),
        home.join(".local/state/navigator")
    );
    assert_eq!(
        state_dir_from(Some(OsStr::new("relative")), home),
        home.join(".local/state/navigator")
    );
}

/// Beyond Python's: `--database` is read, the file is opened, and one that
/// cannot be leaves the session in memory with a complaint.
#[test]
fn the_database_opens_or_the_session_remembers_nothing() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("state").join("x.db");
    let arguments =
        parse_arguments(&["--database".to_string(), path.display().to_string()]).unwrap();
    assert_eq!(arguments.database.as_deref(), Some(path.as_path()));
    let other = format!("--database={}", path.display());
    assert_eq!(
        parse_arguments(&[other]).unwrap().database,
        Some(path.clone())
    );
    assert!(parse_arguments(&["--database".to_string()]).is_err());
    assert_eq!(open_database(Some(&path)), None);
    assert_eq!(navkit::database::shared().path(), Some(path.clone()));
    assert!(path.exists());

    let blocked = temporary.path().join("file");
    fs::write(&blocked, "").unwrap();
    let inside = blocked.join("x.db");
    let complaint = open_database(Some(&inside)).unwrap();
    assert!(
        complaint.starts_with(&format!("{}: ", inside.display()))
            && complaint.ends_with("; remembering nothing this session"),
        "{complaint}"
    );
    assert_eq!(navkit::database::shared().path(), None);
    navml::history::shared().borrow().add("x", "kept");
    assert_eq!(navml::history::shared().borrow().entries("x"), ["kept"]);

    let _state = StateDirectory::new(temporary.path());
    assert_eq!(database_path(), temporary.path().join(DATABASE_NAME));
}

/// Points [`settings::state_dir`] at `directory` until dropped.
struct StateDirectory;

impl StateDirectory {
    fn new(directory: &Path) -> StateDirectory {
        hooks::STATE_DIR.with(|cell| *cell.borrow_mut() = Some(directory.to_path_buf()));
        StateDirectory
    }
}

impl Drop for StateDirectory {
    fn drop(&mut self) {
        hooks::STATE_DIR.with(|cell| *cell.borrow_mut() = None);
    }
}

#[test]
fn a_missing_file_is_written_with_every_default() {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let path = config_path();
    assert!(!path.exists());
    assert!(load_settings(None).is_empty());
    let text = fs::read_to_string(&path).unwrap();
    let settings = settings::shared();
    for section in settings.sections() {
        assert!(text.contains(&format!("[{}]", section.name())));
        for field in section.fields() {
            assert!(
                text.contains(&format!("\n{} = ", field.key)),
                "{}",
                field.key
            );
        }
    }
    // The option's comment on its line at a fixed column; the section's under its header.
    assert!(text.contains(&format!(
        "\nclock = yes{}# Show the clock at the menu bar's right end\n",
        " ".repeat(33)
    )));
    assert!(text.contains("[interface]\n# Options > Configuration > Interface"));
    assert_eq!(settings.path(), Some(path));
}

#[test]
fn what_is_written_reads_back_the_same() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    let settings = settings::shared();
    settings.interface.clock.set(false);
    settings.editor.tab_size.set(4);
    settings.panel_defaults.sort_by.set("size".to_string());
    settings.save(Some(&path), None).unwrap();
    let other = Settings::new();
    assert!(other.load(&path).unwrap().is_empty());
    for (mine, theirs) in settings.sections().iter().zip(other.sections()) {
        assert_eq!(mine.values(), theirs.values());
    }
}

#[test]
fn a_value_edited_by_hand_is_read() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(
        &path,
        "[interface]\nclock = off   # mine\n[editor]\ntab_size = 2 ; also mine\n",
    )
    .unwrap();
    let settings = settings::shared();
    assert!(settings.load(&path).unwrap().is_empty());
    assert!(!settings.interface.clock.get());
    assert_eq!(settings.editor.tab_size.get(), 2);
    // Keys the file left out keep their defaults.
    assert!(settings.confirmations.erase_single.get());
}

#[test]
fn a_bad_value_keeps_its_default_and_says_so() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(
        &path,
        "[interface]\nclock = maybe\n[editor]\ntab_size = wide\n[panel_defaults]\nsort_by = colour\n",
    )
    .unwrap();
    let settings = settings::shared();
    let warnings = settings.load(&path).unwrap();
    assert_eq!(warnings.len(), 3);
    assert!(warnings[0].contains("clock") && warnings[0].contains("yes or no"));
    assert!(settings.interface.clock.get());
    assert_eq!(settings.editor.tab_size.get(), 8);
    assert_eq!(settings.panel_defaults.sort_by.get(), "name");
}

#[test]
fn unknown_keys_and_sections_survive_a_save() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(
        &path,
        "[interface]\nclock = no\nfuture = 1\n[mine]\nx = y\n",
    )
    .unwrap();
    let settings = settings::shared();
    settings.load(&path).unwrap();
    settings.save(Some(&path), None).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("future = 1"));
    assert!(text.contains("[mine]\nx = y"));
    assert!(text.contains("clock = no"));
}

#[test]
fn a_dropped_dos_option_is_read_quietly_and_not_written_back() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(
        &path,
        "[system]\nfast_execution = yes\nfuture = 1\n\
         [file_manager]\ndescription_files = descript.ion\n",
    )
    .unwrap();
    let settings = settings::shared();
    assert!(settings.load(&path).unwrap().is_empty());
    settings.save(Some(&path), None).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("fast_execution") && !text.contains("description_files"));
    assert!(text.contains("future = 1"));
}

#[test]
fn a_renamed_choice_is_read_quietly_and_written_new() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(
        &path,
        "[panel_defaults]\nsort_by = group\nleft_panel = Drive\n",
    )
    .unwrap();
    let settings = settings::shared();
    assert!(settings.load(&path).unwrap().is_empty());
    let defaults = settings.panel_defaults;
    assert_eq!(
        (defaults.sort_by.get(), defaults.left_panel.get()),
        ("type".to_string(), "files".to_string())
    );
    settings.save(Some(&path), None).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("sort_by = type") && text.contains("left_panel = files"));
}

#[test]
fn saving_one_section_keeps_an_edit_made_to_another() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    let settings = settings::shared();
    settings.save(Some(&path), None).unwrap();
    // Edited by hand while Navigator runs ...
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("tab_size = 8", "tab_size = 3")).unwrap();
    // ... and then a dialog's OK saves another section.
    settings.interface.clock.set(false);
    settings.save(Some(&path), Some("interface")).unwrap();
    let other = Settings::new();
    other.load(&path).unwrap();
    assert_eq!(other.editor.tab_size.get(), 3);
    assert!(!other.interface.clock.get());
}

#[test]
fn an_unreadable_file_leaves_the_defaults() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(&path, "not an ini file\n").unwrap();
    let settings = settings::shared();
    settings.interface.clock.set(false);
    let complaints = load_settings(Some(&path));
    assert!(settings.interface.clock.get());
    assert_eq!(complaints.len(), 1);
    assert!(complaints[0].contains("using the default settings"));
}

#[test]
fn check_boxes_map_to_fields_in_the_dialogs_order() {
    let section = InterfaceData::new();
    section.reset();
    // Clock (bit 0), the two stored positions (bits 7, 8) and the two
    // histories (bits 9, 10) on by default, Hide status line (bit 2) set here.
    section.hide_status_line.set(true);
    assert_eq!(section.to_bits(InterfaceData::OPTIONS), 0b111_1000_0101);
    let values = from_bits(InterfaceData::OPTIONS, 0b10);
    assert_eq!(values[0], ("clock", Value::Bool(false)));
    assert_eq!(values[1], ("hide_menu_bar", Value::Bool(true)));
    let keys: Vec<&str> = values.iter().map(|(key, _)| *key).collect();
    assert_eq!(keys, InterfaceData::OPTIONS);
}

// -- the command line over the file ---------------------------------------------

/// Python's test replaces `Navigator` with a refusal; here what shows that
/// nothing was started is the settings file, which a start writes when it is
/// missing.
#[test]
fn nav_refuses_to_start_inside_navigator() {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let directory = temporary.path().display().to_string();
    assert_eq!(
        crate::run(&[directory], true),
        std::process::ExitCode::FAILURE
    );
    assert!(!config_path().exists());
    assert_eq!(
        crate::run(&["--list-themes".to_string()], true),
        std::process::ExitCode::SUCCESS
    );
}

/// Beyond Python's: an empty marker is no marker, so `NAVIGATOR= nav`
/// still starts.
#[test]
fn an_empty_marker_does_not_count() {
    assert!(crate::is_marked(Some(OsStr::new("1"))));
    assert!(!crate::is_marked(Some(OsStr::new(""))));
    assert!(!crate::is_marked(None));
}

#[test]
fn a_flag_wins_over_the_file_and_is_not_written_back() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(&path, "[appearance]\ndim_modal = no\n").unwrap();
    let directory = temporary.path().display().to_string();
    let config = path.display().to_string();
    let run = |extra: &[&str]| {
        let mut words: Vec<String> = vec!["--config".into(), config.clone()];
        words.extend(extra.iter().map(|word| word.to_string()));
        words.push(directory.clone());
        let arguments = parse_arguments(&words).unwrap();
        assert!(load_settings(arguments.config.as_deref()).is_empty());
        dim_modal(&arguments, &settings::shared())
    };
    assert!(!run(&[]));
    assert!(run(&["--dim-modal"]));
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("dim_modal = no")
    );
}

// -- the dialogs ------------------------------------------------------------------

#[test]
fn interface_ok_applies_and_saves() {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let mut app = navigator_in(temporary.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (dialog, clock) = (seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            run_command(InterfaceSetup),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let id = modal_id(context);
                let found = tree.get::<InterfaceDialog>(id);
                dialog.lock().unwrap().push(found.is_some());
                let options = tree
                    .find::<CheckBoxes>(found.unwrap().options)
                    .unwrap()
                    .value;
                options.set(options.get() & !1);
            }),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                clock
                    .lock()
                    .unwrap()
                    .push(tree.geometry(shell.clock).visible.get());
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, false]);
    assert!(!settings::shared().interface.clock.get());
    assert!(
        fs::read_to_string(config_path())
            .unwrap()
            .contains("clock = no")
    );
}

#[test]
fn history_size_is_typed_in_interface_setup_and_sizes_every_history() {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let mut app = navigator_in(temporary.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (before, typed, after) = (seen.clone(), seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            Action::call(move |_| {
                let limit = navml::history::shared().borrow().limit;
                before.lock().unwrap().push(limit.to_string());
            }),
            run_command(InterfaceSetup),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let dialog = tree.get::<InterfaceDialog>(modal_id(context)).unwrap();
                let size = tree.get::<MaskedField>(dialog.history_size).unwrap().value;
                typed.lock().unwrap().push(size.get());
                size.set("007".to_string());
            }),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
            Action::call(move |_| {
                let limit = navml::history::shared().borrow().limit;
                after.lock().unwrap().push(limit.to_string());
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), ["50", "050", "7"]);
    assert_eq!(settings::shared().interface.history_size.get(), 7);
    assert!(
        fs::read_to_string(config_path())
            .unwrap()
            .contains("history_size = 7")
    );
}

/// Interface Setup with `typed` in *History size*, OK'd: the size it leaves.
fn history_size_after(typed: &'static str) -> i32 {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let mut app = navigator_in(temporary.path());
    run_app(
        &mut app,
        vec![
            run_command(InterfaceSetup),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let dialog = tree.get::<InterfaceDialog>(modal_id(context)).unwrap();
                let size = tree.get::<MaskedField>(dialog.history_size).unwrap().value;
                size.set(typed.to_string());
            }),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    settings::shared().interface.history_size.get()
}

#[test]
fn a_history_size_of_nought_keeps_one_and_nothing_typed_keeps_the_old() {
    // Beyond Python's tests: mutations showed both floors uncaught.
    assert_eq!(history_size_after("000"), 1);
    // The thread's settings, as the first left them.
    settings::shared().interface.history_size.set(12);
    assert_eq!(history_size_after(""), 12);
    assert_eq!(crate::models::file_record::history_limit(0), 1);
    assert_eq!(crate::models::file_record::history_limit(-3), 1);
    assert_eq!(crate::models::file_record::history_limit(7), 7);
}

#[test]
fn cancel_changes_nothing() {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let mut app = navigator_in(temporary.path());
    run_app(
        &mut app,
        vec![
            run_command(SetupConfirmation),
            Action::call(|_| {}),
            Action::call(|context| {
                let tree = &context.tree;
                let id = modal_id(context);
                let dialog = tree
                    .get::<crate::widgets::setup::confirmations_dialog::ConfirmationsDialog>(id);
                tree.find::<CheckBoxes>(dialog.unwrap().options)
                    .unwrap()
                    .value
                    .set(0);
            }),
            KeyEvent::new("escape").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let confirmations = settings::shared().confirmations;
    assert_ne!(confirmations.to_bits(ConfirmsData::OPTIONS), 0);
    assert!(!config_path().exists());
}

#[test]
fn editor_viewer_saves_both_its_sections() {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let mut app = navigator_in(temporary.path());
    run_app(
        &mut app,
        vec![
            run_command(EditorDefaults),
            Action::call(|_| {}),
            Action::call(|context| {
                let tree = &context.tree;
                let id = modal_id(context);
                let dialog = tree.get::<EditorDefaultsDialog>(id).unwrap();
                tree.get::<MaskedField>(dialog.tab_size)
                    .unwrap()
                    .value
                    .set("004".to_string());
                // Wrap lines.
                tree.find::<CheckBoxes>(dialog.viewer)
                    .unwrap()
                    .value
                    .set(0b10);
            }),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    let settings = settings::shared();
    assert_eq!(settings.editor.tab_size.get(), 4);
    assert!(settings.viewer.wrap_lines.get());
    let text = fs::read_to_string(config_path()).unwrap();
    assert!(text.contains("tab_size = 4") && text.contains("wrap_lines = yes"));
}

#[test]
fn hiding_the_status_line_hides_the_key_bar() {
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<bool>>>| {
        let seen = seen.clone();
        Action::call(move |context| {
            let tree = &context.tree;
            let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
            seen.lock()
                .unwrap()
                .push(tree.geometry(shell.keybar).visible.get());
        })
    };
    run_app(
        &mut app,
        vec![
            look(&seen),
            Action::call(|_| settings::shared().interface.hide_status_line.set(true)),
            Action::call(|_| {}),
            look(&seen),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, false]);
}

// -- what the settings change -----------------------------------------------------

#[test]
fn a_new_panel_takes_show_hidden_from_the_settings() {
    settings::shared().system.show_hidden.set(false);
    let mut tree = navkit::Tree::new();
    let panel = Panel::insert(&mut tree, navkit::Frame::default());
    assert!(!tree.get::<Panel>(panel).unwrap().show_hidden.get());
}

/// The top dialog's title, if any, and whether the loop still runs.
type Seen = (Option<String>, bool);

#[test]
fn exit_confirmation_asks_and_no_keeps_running() {
    let temporary = TempDir::new().unwrap();
    assert!(settings::shared().confirmations.exit.get());
    let mut app = navigator_in(temporary.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<Seen>>>| {
        let seen = seen.clone();
        Action::call(move |context| {
            let title = context
                .tree
                .modal()
                .map(|id| context.tree.find::<Dialog>(id).unwrap().modal().title.get());
            seen.lock().unwrap().push((title, context.is_running()));
        })
    };
    run_app(
        &mut app,
        vec![
            super::alt_x().into(),
            Action::call(|_| {}),
            look(&seen),
            KeyEvent {
                char: Some('n'),
                alt: true,
                ..KeyEvent::new("n")
            }
            .into(),
            Action::call(|_| {}),
            look(&seen),
        ],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(Some("Exit".to_string()), true), (None, true)]
    );
}

#[test]
fn without_erase_confirmation_f8_deletes_without_asking() {
    let temporary = TempDir::new().unwrap();
    settings::shared().confirmations.erase_single.set(false);
    fs::write(temporary.path().join("one.txt"), "x").unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    run_app_settling(
        &mut app,
        vec![
            cursor_on("one.txt"),
            KeyEvent::new("f8").into(),
            Action::call(move |context| look.lock().unwrap().push(context.tree.modal())),
            Action::call(|_| {}),
        ],
        Duration::from_millis(200),
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [None]);
    assert!(!temporary.path().join("one.txt").exists());
}

// -- beyond Python's tests: what mutations showed nothing checked -----------------

fn loaded(text: &str) -> Result<Vec<String>, crate::settings::LoadError> {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("n.ini");
    fs::write(&path, text).unwrap();
    settings::shared().load(&path)
}

#[test]
fn keys_are_read_case_folded_and_after_a_colon_too() {
    assert!(
        loaded("[interface]\nClock: no\n[editor]\nTAB_SIZE = 3\n")
            .unwrap()
            .is_empty()
    );
    let settings = settings::shared();
    assert!(!settings.interface.clock.get());
    assert_eq!(settings.editor.tab_size.get(), 3);
}

#[test]
fn a_continued_value_keeps_its_lines() {
    loaded("[mine]\nx = first\n  second\n").unwrap();
    let text = settings::shared().render();
    assert!(text.contains("first") && text.contains("second"), "{text}");
}

#[test]
fn a_section_given_twice_is_refused() {
    assert!(loaded("[interface]\n[interface]\n").is_err());
}

#[test]
fn the_palette_setting_says_whether_to_pin_the_vga_one() {
    let settings = settings::shared();
    assert!(is_dos_palette(&settings));
    settings.appearance.palette.set("terminal".to_string());
    assert!(!is_dos_palette(&settings));
}

/// Run `actions` on a navigator over `directory`, settling for file work.
fn run_in(directory: &Path, actions: Vec<Action>) -> Application<Navigator> {
    let mut app = navigator_in(directory);
    run_app_settling(&mut app, actions, Duration::from_millis(300)).unwrap();
    app
}

fn modal_seen(seen: &Arc<Mutex<Vec<bool>>>) -> Action {
    let seen = seen.clone();
    Action::call(move |context| seen.lock().unwrap().push(context.tree.modal().is_some()))
}

#[test]
fn erase_multiple_decides_for_tagged_files_not_erase_single() {
    let temporary = TempDir::new().unwrap();
    settings::shared().confirmations.erase_multiple.set(false);
    for name in ["a.txt", "b.txt"] {
        fs::write(temporary.path().join(name), "x").unwrap();
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_in(
        temporary.path(),
        vec![
            cursor_on("a.txt"),
            KeyEvent::new("insert").into(),
            KeyEvent::new("insert").into(),
            KeyEvent::new("f8").into(),
            modal_seen(&seen),
            Action::call(|_| {}),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [false]);
    assert!(!temporary.path().join("a.txt").exists());
    assert!(!temporary.path().join("b.txt").exists());
}

#[test]
fn without_its_confirmation_a_non_empty_directory_goes_unasked() {
    let temporary = TempDir::new().unwrap();
    let confirmations = settings::shared().confirmations;
    confirmations.erase_single.set(false);
    confirmations.erase_non_empty_dir.set(false);
    fs::create_dir(temporary.path().join("full")).unwrap();
    fs::write(temporary.path().join("full/x"), "x").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_in(
        temporary.path(),
        vec![
            cursor_on("full"),
            KeyEvent::new("f8").into(),
            Action::call(|_| {}),
            modal_seen(&seen),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [false]);
    assert!(!temporary.path().join("full").exists());
}

#[test]
fn without_its_confirmation_a_read_only_file_goes_unasked() {
    use std::os::unix::fs::PermissionsExt;
    let temporary = TempDir::new().unwrap();
    let confirmations = settings::shared().confirmations;
    confirmations.erase_single.set(false);
    confirmations.erase_read_only.set(false);
    let file = temporary.path().join("locked.txt");
    fs::write(&file, "x").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_in(
        temporary.path(),
        vec![
            cursor_on("locked.txt"),
            KeyEvent::new("f8").into(),
            Action::call(|_| {}),
            modal_seen(&seen),
        ],
    );
    assert_eq!(*seen.lock().unwrap(), [false]);
    assert!(!file.exists());
}

/// What the quiet console was asked to run after `key` on `one.txt`, and
/// whether a window opened over the file manager.
fn external_after(key: &'static str, configure: fn(&Settings)) -> (Vec<String>, bool) {
    use crate::widgets::shell::console::Console;
    let temporary = TempDir::new().unwrap();
    configure(&settings::shared());
    fs::write(temporary.path().join("one.txt"), "one").unwrap();
    let mut app = navigator_in(temporary.path());
    fn console(context: &AppContext) -> &Console {
        let tree = &context.tree;
        let id = tree.get::<Shell>(tree.root().unwrap()).unwrap().console;
        tree.get::<Console>(id).unwrap()
    }
    let seen = Arc::new(Mutex::new(None));
    let look = seen.clone();
    run_app(
        &mut app,
        vec![
            Action::call(move |context| *console(context).ran.borrow_mut() = Some(Vec::new())),
            cursor_on("one.txt"),
            KeyEvent::new(key).into(),
            Action::call(|_| {}),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let windows = navml::widgets::desktop::Desktop::windows(tree, shell.desktop);
                let ran: Vec<String> = console(context)
                    .ran
                    .borrow()
                    .clone()
                    .unwrap()
                    .into_iter()
                    .map(|(command, _)| command)
                    .collect();
                *look.lock().unwrap() = Some((ran, windows.len() > 1));
            }),
        ],
    )
    .unwrap();
    seen.lock().unwrap().take().unwrap()
}

#[test]
fn without_the_internal_viewer_f3_runs_the_pager() {
    let (ran, opened) = external_after("f3", |settings| settings.system.internal_viewer.set(false));
    assert!(!opened);
    assert_eq!(ran.len(), 1);
    assert!(ran[0].ends_with("/one.txt"), "{ran:?}");
}

#[test]
fn without_the_internal_editor_f4_runs_the_editor() {
    let (ran, opened) = external_after("f4", |settings| settings.system.internal_editor.set(false));
    assert!(!opened);
    assert_eq!(ran.len(), 1);
    assert!(ran[0].ends_with("/one.txt"), "{ran:?}");
}

/// The active window's own widget of type `W`, read with `read`.
fn in_window<T: Send + 'static>(key: &'static str, read: fn(&navkit::Tree, WidgetId) -> T) -> T {
    let temporary = TempDir::new().unwrap();
    fs::write(temporary.path().join("one.txt"), "one\ttab\n").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = seen.clone();
    let mut app = navigator_in(temporary.path());
    run_app(
        &mut app,
        vec![
            cursor_on("one.txt"),
            KeyEvent::new(key).into(),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let desktop = tree
                    .get::<navml::widgets::desktop::Desktop>(shell.desktop)
                    .unwrap();
                let window = desktop.active_window.get_untracked().unwrap();
                look.lock().unwrap().push(read(tree, window));
            }),
        ],
    )
    .unwrap();
    seen.lock().unwrap().pop().unwrap()
}

fn viewer_of(tree: &navkit::Tree, window: WidgetId) -> &FileViewer {
    let viewer = tree.get::<FileWindow>(window).unwrap().viewer;
    tree.get::<FileViewer>(viewer).unwrap()
}

fn editor_of(tree: &navkit::Tree, window: WidgetId) -> &FileEditor {
    let editor = tree.get::<EditWindow>(window).unwrap().editor;
    tree.get::<FileEditor>(editor).unwrap()
}

#[test]
fn the_viewer_opens_in_hex_with_hex_mode_on() {
    settings::shared().viewer.hex_mode.set(true);
    let mode = in_window("f3", |tree, window| viewer_of(tree, window).mode.get());
    assert_eq!(mode, ViewMode::Hex);
}

#[test]
fn the_viewer_wraps_with_wrap_lines_on() {
    settings::shared().viewer.wrap_lines.set(true);
    assert!(in_window("f3", |tree, window| viewer_of(tree, window)
        .wrap
        .get()));
}

#[test]
fn the_editor_takes_its_tab_size_and_blocks_from_the_settings() {
    let editor = settings::shared().editor;
    editor.tab_size.set(4);
    editor.vertical_blocks.set(true);
    let (tab_size, vertical) = in_window("f4", |tree, window| {
        let editor = editor_of(tree, window);
        (editor.tab_size, editor.vertical_blocks.get())
    });
    assert_eq!((tab_size, vertical), (4, true));
}

/// Editor/Viewer's tab size typed as `typed`, then OK: what is kept.
fn tab_size_after_typing(typed: &'static str) -> i32 {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let mut app = navigator_in(temporary.path());
    run_app(
        &mut app,
        vec![
            run_command(EditorDefaults),
            Action::call(|_| {}),
            Action::call(move |context| {
                let tree = &context.tree;
                let dialog = tree.get::<EditorDefaultsDialog>(modal_id(context)).unwrap();
                tree.get::<MaskedField>(dialog.tab_size)
                    .unwrap()
                    .value
                    .set(typed.to_string());
            }),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    settings::shared().editor.tab_size.get()
}

#[test]
fn a_tab_size_with_blanks_reads_them_as_noughts() {
    assert_eq!(tab_size_after_typing("  4"), 4);
}

#[test]
fn a_tab_size_of_nought_becomes_one() {
    assert_eq!(tab_size_after_typing("000"), 1);
}

#[test]
fn an_empty_tag_sign_keeps_the_old_one() {
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    let before = settings::shared().file_manager.tag_sign.get();
    let mut app = navigator_in(temporary.path());
    run_app(
        &mut app,
        vec![
            run_command(FileManagerSetup),
            Action::call(|_| {}),
            Action::call(|context| {
                let tree = &context.tree;
                let dialog = tree.get::<FMSetupDialog>(modal_id(context)).unwrap();
                tree.get::<Field>(dialog.tag_sign)
                    .unwrap()
                    .value
                    .set(String::new());
            }),
            KeyEvent::new("enter").into(),
            Action::call(|_| {}),
        ],
    )
    .unwrap();
    assert!(!before.is_empty());
    assert_eq!(settings::shared().file_manager.tag_sign.get(), before);
    assert!(config_path().exists());
}

#[test]
fn a_hash_not_after_whitespace_is_part_of_the_value() {
    loaded("[mine]\nx = a#b;c  # comment\n").unwrap();
    let text = settings::shared().render();
    assert!(text.contains("x = a#b;c\n"), "{text}");
}

#[test]
fn a_comment_line_does_not_end_a_continued_value() {
    loaded("[mine]\nx = first\n  # a note\n  second\n").unwrap();
    let text = settings::shared().render();
    assert!(text.contains("second"), "{text}");
    assert!(!text.contains("a note"), "{text}");
}

#[test]
fn a_long_option_pushes_its_comment_two_spaces_on() {
    let settings = settings::shared();
    let long = "x".repeat(50);
    settings.system.temp_dir.set(long.clone());
    let text = settings.render();
    assert!(text.contains(&format!("temp_dir = {long}  # ")), "{text}");
}

// -- Interface: the menu bar, the command line, Esc and the caret -----------------

/// The screen's root widget.
fn shell_of(context: &AppContext) -> &Shell {
    let tree = &context.tree;
    tree.get::<Shell>(tree.root().unwrap()).unwrap()
}

/// Run `actions`, each `look` pushing what it reads into the answer.
fn looks<T: Send + 'static>(
    app: &mut Application<Navigator>,
    look: fn(&AppContext) -> T,
    steps: Vec<Option<Action>>,
) -> Vec<T> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let actions = steps
        .into_iter()
        .map(|step| {
            step.unwrap_or_else(|| {
                let seen = seen.clone();
                Action::call(move |context| seen.lock().unwrap().push(look(context)))
            })
        })
        .collect();
    run_app(app, actions).unwrap();
    std::mem::take(&mut *seen.lock().unwrap())
}

fn x_key() -> Action {
    KeyEvent {
        char: Some('x'),
        ..KeyEvent::new("x")
    }
    .into()
}

fn idle() -> Option<Action> {
    Some(Action::call(|_| {}))
}

#[test]
fn a_hidden_menu_bar_gives_its_row_and_shows_only_while_open() {
    settings::shared().interface.hide_menu_bar.set(true);
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = looks(
        &mut app,
        |context| {
            let shell = shell_of(context);
            let tree = &context.tree;
            (
                tree.geometry(shell.menu).visible.get(),
                tree.frame(shell.desktop).y,
            )
        },
        vec![
            None,
            Some(KeyEvent::new("f10").into()),
            idle(),
            None,
            Some(KeyEvent::new("escape").into()),
            idle(),
            None,
        ],
    );
    // The desktop keeps the top row throughout: the open bar floats over it.
    assert_eq!(seen, [(false, 0), (true, 0), (false, 0)]);
}

#[test]
fn a_shown_menu_bar_is_docked_above_the_desktop() {
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = looks(
        &mut app,
        |context| {
            let shell = shell_of(context);
            let tree = &context.tree;
            (
                tree.geometry(shell.menu).visible.get(),
                tree.frame(shell.menu).y,
                tree.frame(shell.desktop).y,
            )
        },
        vec![None],
    );
    assert_eq!(seen, [(true, 0, 1)]);
}

/// The command line's visibility, the desktop's height and the line's text.
fn line_and_desktop(context: &AppContext) -> (bool, i32, String) {
    let shell = shell_of(context);
    let tree = &context.tree;
    (
        tree.geometry(shell.command_line).visible.get(),
        tree.frame(shell.desktop).height,
        tree.get::<CommandLine>(shell.command_line).unwrap().value(),
    )
}

#[test]
fn a_hidden_command_line_gives_its_row_and_takes_no_keys() {
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = looks(
        &mut app,
        line_and_desktop,
        vec![
            None,
            Some(Action::call(|_| {
                settings::shared().interface.hide_command_line.set(true)
            })),
            idle(),
            Some(x_key()),
            idle(),
            None,
        ],
    );
    let [(shown, height, _), (hidden, hidden_height, typed)] = &seen[..] else {
        panic!("{seen:?}");
    };
    assert!(*shown && !*hidden);
    assert_eq!(*hidden_height, height + 1);
    assert_eq!(typed, "");
}

#[test]
fn an_auto_hidden_command_line_shows_only_while_it_has_text() {
    settings::shared()
        .interface
        .auto_hide_command_line
        .set(true);
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = looks(
        &mut app,
        line_and_desktop,
        vec![
            None,
            Some(x_key()),
            idle(),
            None,
            Some(KeyEvent::new("escape").into()),
            idle(),
            None,
        ],
    );
    let visible: Vec<bool> = seen.iter().map(|(visible, _, _)| *visible).collect();
    assert_eq!(visible, [false, true, false]);
    assert_eq!(seen[1].1, seen[0].1 - 1);
    assert_eq!(seen[2].1, seen[0].1);
}

fn esc_twice(ticked: bool) -> Vec<bool> {
    settings::shared().interface.esc_user_screen.set(ticked);
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    looks(
        &mut app,
        |context| shell_of(context).console_visible.get(),
        vec![
            Some(KeyEvent::new("escape").into()),
            idle(),
            None,
            Some(KeyEvent::new("escape").into()),
            idle(),
            None,
        ],
    )
}

#[test]
fn esc_on_an_empty_line_shows_the_user_screen_when_ticked() {
    assert_eq!(esc_twice(true), [true, false]);
}

#[test]
fn esc_on_an_empty_line_does_nothing_unticked() {
    assert_eq!(esc_twice(false), [false, false]);
}

#[test]
fn esc_on_a_line_with_text_clears_it_instead() {
    settings::shared().interface.esc_user_screen.set(true);
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = looks(
        &mut app,
        |context| {
            let (_, _, value) = line_and_desktop(context);
            (value, shell_of(context).console_visible.get())
        },
        vec![
            Some(x_key()),
            Some(KeyEvent::new("escape").into()),
            idle(),
            None,
        ],
    );
    assert_eq!(seen, [(String::new(), false)]);
}

#[test]
fn block_insert_cursor_makes_the_command_lines_caret_a_block() {
    let temporary = TempDir::new().unwrap();
    let mut app = navigator_in(temporary.path());
    run_app(&mut app, vec![x_key(), Action::call(|_| {})]).unwrap();
    let before = app.cursor().unwrap().2;
    settings::shared().interface.block_insert_cursor.set(true);
    run_app(&mut app, vec![Action::call(|_| {})]).unwrap();
    let after = app.cursor().unwrap().2;
    assert_eq!((before.as_str(), after.as_str()), ("default", "block"));
}

/// Beyond Python's tests: a hidden line's commands are off too, so Ctrl+Enter
/// puts no name on it.
#[test]
fn a_hidden_command_line_takes_no_inserted_name() {
    settings::shared().interface.hide_command_line.set(true);
    let temporary = TempDir::new().unwrap();
    fs::write(temporary.path().join("one.txt"), "one").unwrap();
    let mut app = navigator_in(temporary.path());
    let seen = looks(
        &mut app,
        |context| line_and_desktop(context).2,
        vec![
            Some(cursor_on("one.txt")),
            Some(
                KeyEvent {
                    ctrl: true,
                    ..KeyEvent::new("enter")
                }
                .into(),
            ),
            idle(),
            None,
        ],
    );
    assert_eq!(seen, [String::new()]);
}

// -- Use internal terminal: Midnight Commander's Ctrl+O ----------------------------

/// A subshell at its `$ ` prompt whose writes are kept.
fn relayable_subshell() -> crate::subshell::Subshell {
    use navkit::console::ConsoleScreen;
    let screen = std::rc::Rc::new(std::cell::RefCell::new(ConsoleScreen::new(80, 24)));
    let mut shell = crate::subshell::Subshell::new(screen);
    shell.pretend_ready(b"$ ");
    shell
}

fn written(shell: &crate::subshell::Subshell) -> Vec<Vec<u8>> {
    shell.written.borrow().clone().unwrap()
}

#[test]
fn the_relay_shows_the_held_back_prompt_once() {
    let mut shell = relayable_subshell();
    let mut out = Vec::new();
    shell.start_relay();
    out.extend(shell.take_relayed());
    shell.stop_relay();
    shell.start_relay();
    out.extend(shell.take_relayed());
    assert_eq!(out, b"$ ");
}

#[test]
fn a_line_typed_and_abandoned_is_cleared_and_the_prompt_shown_anew() {
    let mut shell = relayable_subshell();
    let mut out = Vec::new();
    shell.start_relay();
    out.extend(shell.take_relayed());
    shell.relay_input(b"ls");
    shell.stop_relay();
    // Ctrl+E, Ctrl+U: the shell's editor forgets it ...
    assert_eq!(written(&shell), [b"ls".to_vec(), b"\x05\x15".to_vec()]);
    // ... and the next time the prompt starts a line of its own.
    shell.start_relay();
    out.extend(shell.take_relayed());
    assert_eq!(out, b"$ \r\n$ ");
}

#[test]
fn a_line_entered_at_the_relayed_shell_waits_for_its_next_prompt() {
    let mut shell = relayable_subshell();
    shell.start_relay();
    shell.relay_input(b"vim\r");
    shell.stop_relay();
    assert_eq!(written(&shell), [b"vim\r".to_vec()]);
    // Not ready: a command the command line sends now waits for the prompt.
    assert!(!shell.is_ready());
}

/// Python's test calls the screen's `respond` directly; here the program
/// asks where the cursor is (`CSI 6n`), and the screen's answer is written
/// down the pty only while the real terminal is not lent out.
#[test]
fn the_relayed_shell_does_not_answer_queries_the_real_terminal_answers() {
    let mut shell = relayable_subshell();
    shell.start_relay();
    let _ = shell.on_output(b"\x1b[6n");
    shell.stop_relay();
    assert!(written(&shell).is_empty());
    let _ = shell.on_output(b"\x1b[6n");
    assert_eq!(written(&shell).len(), 1);
    assert!(written(&shell)[0].ends_with(b"R"));
}

/// A navigator with the internal terminal unticked, and its fake terminal.
fn relaying_app(directory: &Path) -> (Application<Navigator>, FakeTerminal) {
    settings::shared().system.internal_terminal.set(false);
    let terminal = FakeTerminal::new(80, 24);
    let app = navigator_in(directory).with_terminal(terminal.clone());
    (app, terminal)
}

fn ctrl_o() -> Action {
    KeyEvent {
        ctrl: true,
        ..KeyEvent::new("o")
    }
    .into()
}

fn pretend_tty() -> Action {
    Action::call(|context| context.tree.set_tty(true))
}

#[test]
fn without_the_internal_terminal_ctrl_o_lends_the_real_one() {
    use crate::widgets::shell::console::Console;
    let temporary = TempDir::new().unwrap();
    let (mut app, terminal) = relaying_app(temporary.path());
    #[derive(Debug, PartialEq)]
    enum Seen {
        State(bool, bool, bool, bool),
        Left(Vec<u8>),
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<Seen>>>, terminal: &FakeTerminal| {
        let (seen, terminal) = (seen.clone(), terminal.clone());
        Action::call(move |context| {
            let shell = shell_of(context);
            let relayed = context
                .tree
                .get::<Console>(shell.console)
                .unwrap()
                .relayed
                .get();
            seen.lock().unwrap().push(Seen::State(
                context.tree.is_terminal_released(),
                terminal.state().suspended,
                shell.console_visible.get(),
                relayed,
            ));
        })
    };
    let typed = seen.clone();
    run_app(
        &mut app,
        vec![
            pretend_tty(),
            ctrl_o(),
            Action::call(|_| {}),
            look(&seen, &terminal),
            Action::call(move |context| {
                let left = crate::widgets::shell::shell::shell::relayed_input(
                    &mut context.tree,
                    b"ls\x0fX",
                );
                typed.lock().unwrap().push(Seen::Left(left));
            }),
            look(&seen, &terminal),
        ],
    )
    .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            Seen::State(true, true, false, true),
            Seen::Left(b"X".to_vec()),
            Seen::State(false, false, false, false),
        ]
    );
}

#[test]
fn a_command_from_the_line_runs_on_the_real_terminal_and_comes_back() {
    use crate::widgets::shell::console::Console;
    let temporary = TempDir::new().unwrap();
    let (mut app, _terminal) = relaying_app(temporary.path());
    let directory = temporary.path().to_path_buf();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (before, after, ran) = (seen.clone(), seen.clone(), Arc::new(Mutex::new(Vec::new())));
    let ran_seen = ran.clone();
    fn with_shell(context: &mut AppContext, call: impl FnOnce(&mut Shell, &mut navkit::Tree)) {
        let tree = &mut context.tree;
        let root = tree.root().unwrap();
        let mut shell = tree.take_widget::<Shell>(root).unwrap();
        call(&mut shell, tree);
        tree.restore_widget(root, shell);
    }
    run_app(
        &mut app,
        vec![
            pretend_tty(),
            Action::call(|context| {
                let console = shell_of(context).console;
                *context
                    .tree
                    .get::<Console>(console)
                    .unwrap()
                    .ran
                    .borrow_mut() = Some(Vec::new());
            }),
            Action::call(|context| {
                with_shell(context, |shell, tree| shell.run_command(tree, "make"))
            }),
            Action::call(move |context| {
                before
                    .lock()
                    .unwrap()
                    .push(context.tree.is_terminal_released())
            }),
            Action::call(move |context| {
                with_shell(context, |shell, tree| {
                    shell.command_finished(tree, 0, Some(&directory))
                })
            }),
            Action::call(move |context| {
                after
                    .lock()
                    .unwrap()
                    .push(context.tree.is_terminal_released());
                let console = shell_of(context).console;
                let commands = context
                    .tree
                    .get::<Console>(console)
                    .unwrap()
                    .ran
                    .borrow()
                    .clone();
                *ran_seen.lock().unwrap() = commands.unwrap();
            }),
        ],
    )
    .unwrap();
    let ran: Vec<String> = ran
        .lock()
        .unwrap()
        .iter()
        .map(|(command, _)| command.clone())
        .collect();
    assert_eq!(ran, ["make"]);
    assert_eq!(*seen.lock().unwrap(), [true, false]);
}

#[test]
fn without_a_real_terminal_ctrl_o_falls_back_to_the_console() {
    let temporary = TempDir::new().unwrap();
    let (mut app, _terminal) = relaying_app(temporary.path());
    let seen = looks(
        &mut app,
        |context| {
            (
                context.tree.is_terminal_released(),
                shell_of(context).console_visible.get(),
            )
        },
        vec![Some(ctrl_o()), idle(), None],
    );
    assert_eq!(seen, [(false, true)]);
}

// Beyond Python's tests: the relay's rules mutations showed nothing checked.

#[test]
fn a_prompt_printed_while_relayed_goes_to_the_real_terminal() {
    let mut shell = relayable_subshell();
    shell.listen("n");
    shell.start_relay();
    let _ = shell.take_relayed();
    let _ = shell.on_output(b"\x1b]6973;n;A\x07% \x1b]6973;n;B\x07");
    assert_eq!(shell.take_relayed(), b"% ");
}

#[test]
fn a_command_sent_after_typing_at_the_relay_starts_a_new_prompt_line() {
    let mut shell = relayable_subshell();
    shell.start_relay();
    let _ = shell.take_relayed();
    shell.relay_input(b"ls");
    let _ = shell.run("make", None, None);
    // The abandoned line ends, the prompt is shown once, then the command.
    assert_eq!(shell.take_relayed(), b"\r\n$ ");
    assert_eq!(written(&shell).last().unwrap(), b"make\r");
}

#[test]
fn the_echo_of_what_was_typed_still_leaves_it_to_be_cleared() {
    let mut shell = relayable_subshell();
    shell.start_relay();
    shell.relay_input(b"ls");
    let _ = shell.on_output(b"ls");
    shell.stop_relay();
    assert_eq!(written(&shell).last().unwrap(), b"\x05\x15");
}

#[test]
fn a_busy_shell_s_line_is_not_cleared_nor_its_prompt_shown() {
    let mut shell = relayable_subshell();
    shell.busy.set(true);
    shell.start_relay();
    assert!(shell.take_relayed().is_empty());
    shell.busy.set(false);
    shell.relay_input(b"ls");
    shell.busy.set(true);
    shell.stop_relay();
    assert_eq!(written(&shell), [b"ls".to_vec()]);
}

/// A navigator whose screen pretends to be on a real terminal, built but
/// not run: the requests a relay makes stay on the tree to be read.
fn lendable(directory: &Path) -> Application<Navigator> {
    settings::shared().system.internal_terminal.set(false);
    let app = navigator_in(directory);
    app.context.tree.set_tty(true);
    app
}

fn console_of(app: &Application<Navigator>) -> &crate::widgets::shell::console::Console {
    let tree = &app.context.tree;
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    tree.get(shell.console).unwrap()
}

fn toggle(app: &mut Application<Navigator>) {
    let root = app.context.tree.root().unwrap();
    Shell::toggle_console(&mut app.context.tree, root);
}

fn relayed_input(app: &mut Application<Navigator>, data: &[u8]) -> Vec<u8> {
    crate::widgets::shell::shell::shell::relayed_input(&mut app.context.tree, data)
}

#[test]
fn a_lent_terminal_is_not_lent_again() {
    let temporary = TempDir::new().unwrap();
    let mut app = lendable(temporary.path());
    toggle(&mut app);
    toggle(&mut app);
    let releases = app
        .context
        .tree
        .take_terminal_requests()
        .into_iter()
        .filter(|request| matches!(request, navkit::widget::TerminalRequest::Release(_)))
        .count();
    assert_eq!(releases, 1);
}

#[test]
fn a_running_command_gets_ctrl_o_and_kitty_s_ctrl_o_takes_the_terminal_back() {
    let temporary = TempDir::new().unwrap();
    let mut app = lendable(temporary.path());
    toggle(&mut app);
    let console = console_of(&app);
    console.subshell.borrow().written.replace(Some(Vec::new()));
    console.busy.set(true);
    assert!(relayed_input(&mut app, b"\x0f").is_empty());
    assert!(app.context.tree.is_terminal_released());
    console_of(&app).busy.set(false);
    assert_eq!(relayed_input(&mut app, b"a\x1b[111;5ub"), b"b");
    assert!(!app.context.tree.is_terminal_released());
    let written = console_of(&app)
        .subshell
        .borrow()
        .written
        .borrow()
        .clone()
        .unwrap();
    assert_eq!(written, [b"\x0f".to_vec(), b"a".to_vec()]);
}

#[test]
fn taking_the_terminal_back_sends_the_panel_where_the_shell_went() {
    let temporary = TempDir::new().unwrap();
    fs::create_dir(temporary.path().join("elsewhere")).unwrap();
    let mut app = lendable(temporary.path());
    toggle(&mut app);
    let elsewhere = temporary.path().join("elsewhere");
    console_of(&app).subshell.borrow_mut().cwd = Some(elsewhere.clone());
    relayed_input(&mut app, b"\x0f");
    let tree = &app.context.tree;
    let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
    let manager = tree.get::<Manager>(shell.manager).unwrap();
    let panel = tree.get::<Panel>(manager.active_panel.get()).unwrap();
    assert_eq!(panel.path.get(), elsewhere);
}

/// Raise `ShellExited` from the console, as its pty reader does.
fn shell_exits() -> Action {
    Action::call(|context| {
        let console = shell_of(context).console;
        context.tree.emit_soon(
            console,
            crate::widgets::shell::console::console::ShellExited,
        );
    })
}

#[test]
fn a_shell_that_exits_while_it_has_the_terminal_gives_it_back() {
    let temporary = TempDir::new().unwrap();
    let (mut app, _terminal) = relaying_app(temporary.path());
    let seen = looks(
        &mut app,
        |context| context.tree.is_terminal_released(),
        vec![
            Some(pretend_tty()),
            Some(ctrl_o()),
            idle(),
            None,
            Some(shell_exits()),
            idle(),
            None,
        ],
    );
    assert_eq!(seen, [true, false]);
}

#[test]
fn a_shell_that_exits_with_nothing_lent_moves_no_panel() {
    let temporary = TempDir::new().unwrap();
    fs::create_dir(temporary.path().join("elsewhere")).unwrap();
    let elsewhere = temporary.path().join("elsewhere");
    let mut app = navigator_in(temporary.path());
    console_of(&app).subshell.borrow_mut().cwd = Some(elsewhere);
    let seen = looks(
        &mut app,
        |context| {
            let tree = &context.tree;
            let manager = tree.get::<Manager>(shell_of(context).manager).unwrap();
            tree.get::<Panel>(manager.active_panel.get())
                .unwrap()
                .path
                .get()
        },
        vec![Some(shell_exits()), idle(), None],
    );
    assert_eq!(seen, [temporary.path().to_path_buf()]);
}

#[test]
fn a_relayed_pty_is_the_whole_terminal_s_size() {
    let temporary = TempDir::new().unwrap();
    let (mut app, _terminal) = relaying_app(temporary.path());
    let seen = looks(
        &mut app,
        |context| {
            let console = shell_of(context).console;
            let screen = context
                .tree
                .get::<crate::widgets::shell::console::Console>(console)
                .unwrap()
                .screen
                .clone();
            let screen = screen.borrow();
            (screen.columns(), screen.lines())
        },
        vec![None, Some(pretend_tty()), Some(ctrl_o()), idle(), None],
    );
    assert_eq!(seen[1], (80, 24));
    assert!(seen[0].1 < 24, "{seen:?}");
}

// -- Exit dialog: Don't ask again ---------------------------------------------------

/// Alt+X, the box ticked or not, then Alt+`answer`; Python's parametrized
/// `test_dont_ask_again_on_exit`.
fn dont_ask_again_on_exit(tick: bool, answer: &'static str, asks_again: bool, quits: bool) {
    use crate::widgets::shell::exit_dialog::ExitDialog;
    let temporary = TempDir::new().unwrap();
    let _config = config_in(temporary.path());
    settings::shared().confirmations.exit.set(true);
    let mut app = navigator_in(temporary.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (opened, running) = (seen.clone(), seen.clone());
    let mut actions = vec![
        super::alt_x().into(),
        Action::call(|_| {}),
        Action::call(move |context| {
            let modal = context.tree.modal().unwrap();
            let dialog = context.tree.get::<ExitDialog>(modal);
            opened.lock().unwrap().push(dialog.is_some());
            if tick {
                let options = dialog.unwrap().options;
                context
                    .tree
                    .find::<CheckBoxes>(options)
                    .unwrap()
                    .value
                    .set(1);
            }
        }),
        KeyEvent {
            char: Some(answer.chars().next().unwrap()),
            alt: true,
            ..KeyEvent::new(answer)
        }
        .into(),
        Action::call(|_| {}),
    ];
    if !quits {
        actions.push(Action::call(move |context| {
            running.lock().unwrap().push(context.is_running());
        }));
    }
    run_app(&mut app, actions).unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0], "the question is the ExitDialog");
    if !quits {
        assert!(seen[1], "No keeps Navigator running");
    }
    assert_eq!(settings::shared().confirmations.exit.get(), asks_again);
    let saved = fs::read_to_string(config_path()).is_ok_and(|text| text.contains("exit = no"));
    assert_eq!(saved, !asks_again);
}

#[test]
fn dont_ask_again_and_yes_is_saved_and_the_question_gone() {
    dont_ask_again_on_exit(true, "y", false, true);
}

#[test]
fn dont_ask_again_and_no_changes_nothing() {
    dont_ask_again_on_exit(true, "n", true, false);
}

#[test]
fn yes_alone_asks_again_next_time() {
    dont_ask_again_on_exit(false, "y", true, true);
}

#[test]
fn the_exit_question_focuses_yes_and_puts_the_box_after_the_buttons() {
    use crate::widgets::shell::exit_dialog::ExitDialog;
    let mut tree = navkit::Tree::new();
    let id = ExitDialog::insert(&mut tree, navkit::Frame::default());
    tree.set_root(Some(id));
    let dialog = tree.get::<ExitDialog>(id).unwrap();
    let (yes, no, options) = (dialog.base.ok, dialog.base.no, dialog.options);
    let order = tree.focusable(id);
    assert_eq!(order.first(), Some(&yes));
    assert_eq!(order.last(), Some(&options));
    assert!(order.contains(&no));
}

/// Beyond Python's: LF leads the line divisor, and the default is LF.
#[test]
fn the_line_divisor_lists_lf_first_and_starts_on_it() {
    use navml::widgets::dialog::radio_buttons::RadioButtons;
    let mut tree = navkit::Tree::new();
    let id = EditorDefaultsDialog::insert(&mut tree, navkit::Frame::default());
    let dialog = tree.get::<EditorDefaultsDialog>(id).unwrap();
    let radio = tree.find::<RadioButtons>(dialog.line_divisor).unwrap();
    assert_eq!(radio.value.get(), 0);
    assert_eq!(radio.items.get()[0], "LF");
}

/// Beyond Python's: a backslash is a POSIX shell's escape, not DOS's path
/// separator, so a name inserted after one is a word of its own.
#[test]
fn an_inserted_name_after_a_backslash_is_a_word_of_its_own() {
    let mut tree = navkit::Tree::new();
    let id = CommandLine::insert(&mut tree, navkit::Frame::default());
    let line = tree.get::<CommandLine>(id).unwrap();
    line.set_text("echo a\\");
    line.insert_name("b");
    assert_eq!(line.value(), "echo a\\ b ");
}

// -- File Manager Setup, New Manager defaults, the editor's Auto indent -----------

/// `alpha/`, `pack.zip` and `plain` (one indented line), with the
/// settings file in a directory of the test's own.
fn listing() -> (TempDir, std::path::PathBuf, impl Drop + use<>) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let config = config_in(&root);
    let root = root.join("listing");
    fs::create_dir_all(root.join("alpha")).unwrap();
    fs::write(root.join("pack.zip"), "x").unwrap();
    fs::write(root.join("plain"), "    indented\n").unwrap();
    (directory, root, config)
}

fn left_panel(context: &AppContext) -> &Panel {
    super::copy_dialog::left_of(&context.tree)
}

fn manager_in(context: &AppContext) -> (WidgetId, &Manager) {
    let tree = &context.tree;
    let id = tree.get::<Shell>(tree.root().unwrap()).unwrap().manager;
    (id, tree.get::<Manager>(id).unwrap())
}

fn press(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn character(char: char) -> Action {
    KeyEvent {
        char: Some(char),
        ..KeyEvent::new(char.to_string())
    }
    .into()
}

#[test]
fn without_space_toggles_space_types() {
    let (_directory, root, _config) = listing();
    settings::shared()
        .file_manager
        .space_toggles_selection
        .set(false);
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let note = seen.clone();
    run_app(
        &mut app,
        vec![
            press("down"),
            character(' '),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let line = tree.get::<CommandLine>(shell.command_line).unwrap().value();
                note.lock()
                    .unwrap()
                    .push((left_panel(context).marked.get().len(), line));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(0, " ".to_string())]);
}

#[test]
fn without_bs_upper_dir_backspace_stays() {
    let (_directory, root, _config) = listing();
    settings::shared().file_manager.bs_upper_dir.set(false);
    let mut app = navigator_in(&root);
    let alpha = root.join("alpha");
    run_app(
        &mut app,
        vec![
            Action::call(move |context| left_panel(context).path.set(alpha)),
            press("backspace"),
        ],
    )
    .unwrap();
    let left = super::copy_dialog::left_of(&app.context.tree);
    assert_eq!(left.path.get(), root.join("alpha"));
}

/// Beyond Python's: Shift+Backspace still goes up with the box unticked.
#[test]
fn without_bs_upper_dir_shift_backspace_still_goes_up() {
    let (_directory, root, _config) = listing();
    settings::shared().file_manager.bs_upper_dir.set(false);
    let mut app = navigator_in(&root);
    let alpha = root.join("alpha");
    run_app(
        &mut app,
        vec![
            Action::call(move |context| left_panel(context).path.set(alpha)),
            Action::from(KeyEvent {
                shift: true,
                ..KeyEvent::new("backspace")
            }),
        ],
    )
    .unwrap();
    let left = super::copy_dialog::left_of(&app.context.tree);
    assert_eq!(left.path.get(), root);
}

#[test]
fn without_del_erases_del_is_disabled_and_f8_is_not() {
    use crate::widgets::manager::commands::Delete;
    use navkit::Widget as _;

    let (_directory, root, _config) = listing();
    settings::shared().file_manager.del_erases.set(false);
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let note = seen.clone();
    run_app(
        &mut app,
        vec![
            Action::call(|_| {}),
            Action::call(move |context| {
                left_panel(context).cursor.set(2);
                let (id, manager) = manager_in(context);
                let tree = &context.tree;
                note.lock().unwrap().push((
                    manager.enables(id, tree, &Delete { by_key: true }),
                    manager.enables(id, tree, &Delete::default()),
                ));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [(false, true)]);
}

#[test]
fn column_titles_come_and_go_with_the_setting() {
    let (_directory, root, _config) = listing();
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (first, second) = (seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            Action::call(|context| left_panel(context).cycle_view_mode()),
            Action::call(move |context| {
                first.lock().unwrap().push(left_panel(context).header.get())
            }),
            Action::call(|_| settings::shared().file_manager.column_titles.set(false)),
            Action::call(|_| {}),
            Action::call(move |context| {
                second
                    .lock()
                    .unwrap()
                    .push(left_panel(context).header.get())
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [1, 0]);
}

#[test]
fn the_tag_sign_is_the_settings_and_can_be_switched_off() {
    let (_directory, root, _config) = listing();
    settings::shared()
        .file_manager
        .tag_sign
        .set("*".to_string());
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (first, second) = (seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            Action::call(move |context| first.lock().unwrap().push(left_panel(context).tag_char())),
            Action::call(|_| settings::shared().file_manager.tag_character.set(false)),
            Action::call(move |context| {
                second.lock().unwrap().push(left_panel(context).tag_char())
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some('*'), None]);
}

/// Beyond Python's: an empty sign is `√`, and a sign the ASCII tier cannot
/// draw is `+` there, while an ASCII one stays.
#[test]
fn an_empty_tag_sign_is_the_check_and_ascii_keeps_only_ascii() {
    use navkit::capabilities::FULL;
    use navkit::glyphs::GLYPHS_ASCII;

    let (_directory, root, _config) = listing();
    let ascii = |root: &Path| {
        Navigator::application(root.to_path_buf(), root.to_path_buf(), default_scheme())
            .unwrap()
            .with_terminal(FakeTerminal::with_info(
                80,
                24,
                navkit::TerminalInfo {
                    glyphs: GLYPHS_ASCII,
                    ..FULL
                },
            ))
    };
    let setup = settings::shared().file_manager;
    setup.tag_sign.set(String::new());
    let app = navigator_in(&root);
    assert_eq!(
        super::copy_dialog::left_of(&app.context.tree).tag_char(),
        Some('√')
    );
    let app = ascii(&root);
    assert_eq!(
        super::copy_dialog::left_of(&app.context.tree).tag_char(),
        Some('+')
    );
    setup.tag_sign.set("#x".to_string());
    assert_eq!(
        super::copy_dialog::left_of(&app.context.tree).tag_char(),
        Some('#')
    );
}

#[test]
fn without_files_highlight_every_file_is_plain() {
    use navml::widgets::dialog::list_viewer::ListPainter;

    let (_directory, root, _config) = listing();
    settings::shared().panel_defaults.files_highlight.set(false);
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let note = seen.clone();
    run_app(
        &mut app,
        vec![
            Action::call(|_| {}),
            Action::call(move |context| {
                let panel = left_panel(context);
                let index = panel
                    .entries()
                    .iter()
                    .position(|entry| entry.name == "pack.zip")
                    .unwrap();
                let item = panel.items.get()[index].clone();
                let style = ListPainter::row_style(panel, panel, index, &item);
                note.lock()
                    .unwrap()
                    .push(style == panel.geometry.part_style("row", &[], &[]));
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true]);
}

#[test]
fn the_info_line_shows_only_what_the_defaults_ask_for() {
    let (_directory, root, _config) = listing();
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<String>>>| {
        let seen = seen.clone();
        Action::call(move |context| seen.lock().unwrap().push(left_panel(context).footer_text()))
    };
    run_app(
        &mut app,
        vec![
            cursor_on("plain"),
            Action::call(|context| {
                left_panel(context)
                    .marked
                    .set(["pack.zip".to_string()].into_iter().collect())
            }),
            Action::call(|_| {}),
            look(&seen),
            Action::call(|_| settings::shared().panel_defaults.selected_files.set(false)),
            look(&seen),
            Action::call(|_| settings::shared().panel_defaults.current_file.set(false)),
            look(&seen),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].contains("selected files"), "{}", seen[0]);
    assert_eq!(seen[1..], [" plain ".to_string(), String::new()]);
}

#[test]
fn without_auto_indent_enter_starts_the_new_line_at_the_margin() {
    let (_directory, root, _config) = listing();
    settings::shared().editor.auto_indent.set(false);
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let note = seen.clone();
    run_app(
        &mut app,
        vec![
            cursor_on("plain"),
            press("f4"),
            // Read on a thread: the editor is up once nothing is waiting.
            Action::until(|context| context.tree.tasks().is_empty()),
            press("end"),
            press("enter"),
            character('x'),
            Action::call(move |context| {
                let tree = &context.tree;
                let shell = tree.get::<Shell>(tree.root().unwrap()).unwrap();
                let desktop = tree
                    .get::<navml::widgets::desktop::Desktop>(shell.desktop)
                    .unwrap();
                let window = tree
                    .get::<EditWindow>(desktop.active_window.get().unwrap())
                    .unwrap();
                let editor = tree.get::<FileEditor>(window.editor).unwrap();
                note.lock().unwrap().push(editor.encode());
            }),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], b"    indented\nx\n");
}

/// Beyond Python's: with *Column titles* off the heading row is not drawn,
/// though the dividers still are.
#[test]
fn without_column_titles_no_heading_is_painted() {
    use super::copy_dialog::screen_text;

    let (_directory, root, _config) = listing();
    let mut app = navigator_in(&root);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let look = |seen: &Arc<Mutex<Vec<String>>>| {
        let seen = seen.clone();
        Action::call(move |context| {
            let screen = screen_text(context);
            seen.lock()
                .unwrap()
                .push(screen.lines().nth(2).unwrap().to_string());
        })
    };
    run_app(
        &mut app,
        vec![
            Action::call(|context| left_panel(context).cycle_view_mode()),
            Action::call(|_| {}),
            look(&seen),
            Action::call(|_| settings::shared().file_manager.column_titles.set(false)),
            Action::call(|_| {}),
            look(&seen),
        ],
    )
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen[0].contains("Size"), "{}", seen[0]);
    assert!(!seen[1].contains("Size"), "{}", seen[1]);
    assert!(seen[1].contains('│'), "{}", seen[1]);
}

#[test]
fn use_system_clipboard_switches_the_applications() {
    let directory = TempDir::new().unwrap();
    let mut app = navigator_in(directory.path());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (before, after) = (seen.clone(), seen.clone());
    run_app(
        &mut app,
        vec![
            Action::call(move |context| {
                before
                    .lock()
                    .unwrap()
                    .push(context.tree.system_clipboard().get_untracked())
            }),
            Action::call(|_| settings::shared().system.system_clipboard.set(false)),
            Action::call(|_| {}),
            Action::call(move |context| {
                after
                    .lock()
                    .unwrap()
                    .push(context.tree.system_clipboard().get_untracked())
            }),
        ],
    )
    .unwrap();
    assert_eq!(*seen.lock().unwrap(), [true, false]);
}
