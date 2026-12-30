//! F2's user menu: `dn.mnu` (USERMENU.PAS), its macros, and running an item
//! -- Python's `test_user_menu.py`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use navkit::testing::{Action, run_app};
use navkit::{KeyEvent, Tree, WidgetId};
use navml::widgets::desktop::Desktop;
use navml::widgets::dialog::control::control::parse_shortcut;
use navml::widgets::dialog::dialog::Dialog;
use navml::widgets::dialog::field::Field;
use navml::widgets::menu::menu_box::MenuBox;
use navml::widgets::menu::menu_item::MenuItem;
use navml::widgets::menu::popup_menu::PopupMenu;
use navml::widgets::menu::sub_menu::SubMenu;
use tempfile::TempDir;

use super::{quiet_navigator, the_manager};
use crate::settings::hooks::CONFIG_DIR;
use crate::usermenu::{Extra, Side, caption, expand, find_menu, parse, script_text};
use crate::widgets::Shell;
use crate::widgets::editor::edit_window::EditWindow;
use crate::widgets::editor::file_editor::FileEditor;
use crate::widgets::manager::panel::Panel;
use crate::widgets::shell::console::Console;
use crate::widgets::shell::menu_params_dialog::MenuParamsDialog;

const SAMPLE: &str = r#"; DN's example, and then some
>1 ~W~indows
    win
>1
>1 ~F~ormat
  >2 1.4~4~ Mb
    format a: /f:1440
  >2 ~D~efine...
    <Format what
    <=format a:
    %3 %4
>>1 F5 ~E~dit !.!
    ; open it
    vi !\!.!

    cp %1 $\ %%3 $$HOME
"#;

fn menu(text: &str) -> crate::usermenu::Menu {
    parse(text, Path::new("dn.mnu"), false)
}

fn captions_of(entries: &[crate::usermenu::Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.caption.as_str()).collect()
}

#[test]
fn items_nest_by_level_and_a_bare_level_is_a_line() {
    let read = menu(SAMPLE);
    let top = &read.items;
    assert_eq!(
        captions_of(top),
        ["~W~indows", "", "~F~ormat", "F5 ~E~dit !.!"]
    );
    assert!(top[1].is_line() && !top[0].is_line());
    assert_eq!(captions_of(&top[2].children), ["1.4~4~ Mb", "~D~efine..."]);
    assert_eq!(top[3].fkey().as_deref(), Some("f5"));
    assert_eq!(top[0].fkey(), None);
    assert_eq!(
        menu(">x nothing\n>0 nor this\n>2 deep\n").items[0].caption,
        "deep"
    );
    // Beyond Python's: every item, depth first.
    let walked: Vec<&str> = read
        .walk()
        .iter()
        .map(|entry| entry.caption.as_str())
        .collect();
    assert_eq!(
        walked,
        [
            "~W~indows",
            "",
            "~F~ormat",
            "1.4~4~ Mb",
            "~D~efine...",
            "F5 ~E~dit !.!"
        ]
    );
}

#[test]
fn an_items_lines_run_to_the_next_item_and_say_whether_to_ask() {
    let read = menu(SAMPLE);
    let [windows, _, format, edit] = &read.items[..] else {
        panic!("four items");
    };
    assert_eq!(read.commands(windows).lines, ["win"]);
    assert!(!read.commands(windows).asks);
    assert!(read.commands(format).lines.is_empty());
    let define = read.commands(&format.children[1]);
    assert!(define.asks);
    assert_eq!(define.title, "Format what");
    assert_eq!(define.default, "format a:");
    assert_eq!(define.lines, ["%3 %4"]);
    // Comments and blank lines go; %%3 is a literal, not a parameter.
    assert_eq!(
        read.commands(edit).lines,
        ["vi !\\!.!", "cp %1 $\\ %%3 $$HOME"]
    );
    assert!(!read.commands(edit).asks);
    let asking = menu(">1 x\n  echo %3\n");
    assert!(asking.commands(&asking.items[0]).asks);
}

fn active() -> Side {
    Side::of(
        Path::new("/home/me/my dir"),
        Some("read me.txt"),
        "/tmp/a.lst",
    )
}

fn passive() -> Side {
    Side::of(Path::new("/"), Some("archive.tar.gz"), "-")
}

fn quoted(text: &str) -> String {
    expand(text, &active(), &passive(), Extra::default(), true)
}

#[test]
fn the_macros_are_dns_and_quoted_only_where_a_name_needs_it() {
    assert_eq!(quoted("!.!"), "'read me'.txt");
    assert_eq!(quoted("!\\!.!"), "'/home/me/my dir/''read me'.txt");
    assert_eq!(quoted("!/"), "'/home/me/my dir'");
    assert_eq!(quoted("[!:]"), "[]");
    assert_eq!(quoted("$ .$ $\\ $/"), "archive.tar .gz / /");
    assert_eq!(quoted("$$HOME !! %%"), "$HOME ! %");
    let extra = Extra {
        script: "/s.sh",
        params: "a b",
    };
    assert_eq!(
        expand("%0 %1 %2 %3 %4 %5", &active(), &passive(), extra, true),
        "/s.sh /tmp/a.lst - a b "
    );
    let item = &menu(">1 Edit !.! in $/").items[0];
    assert_eq!(
        caption(item, &active(), &passive()),
        "Edit read me.txt in /"
    );
}

#[test]
fn what_a_macro_puts_in_is_never_read_as_another() {
    let side = Side::of(Path::new("/x"), Some("100%1!.txt"), "-");
    assert_eq!(
        expand("!.!", &side, &passive(), Extra::default(), false),
        "100%1!.txt"
    );
}

#[test]
fn a_dot_file_has_no_extension_and_the_script_is_every_line_expanded() {
    assert_eq!(
        Side::of(Path::new("/"), Some(".bashrc"), "-").name,
        ".bashrc"
    );
    let read = menu(SAMPLE);
    let text = script_text(
        &read.commands(&read.items[3]),
        &active(),
        &passive(),
        "/s.sh",
        "",
    );
    assert_eq!(
        text,
        "vi '/home/me/my dir/''read me'.txt\ncp /tmp/a.lst / %3 $HOME\n"
    );
}

#[test]
fn the_local_menu_is_the_nearest_above_else_the_global_one() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let global = root.join("config").join("navigator").join("dn.mnu");
    let deep = root.join("a").join("b");
    fs::create_dir_all(&deep).unwrap();
    assert_eq!(find_menu(&deep, &global, false), None);
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(&global, ">1 g\n").unwrap();
    assert_eq!(
        find_menu(&deep, &global, false),
        Some((global.clone(), true))
    );
    fs::write(root.join("a").join("dn.mnu"), ">1 l\n").unwrap();
    assert_eq!(
        find_menu(&deep, &global, false),
        Some((root.join("a").join("dn.mnu"), false))
    );
    assert_eq!(find_menu(&deep, &global, true), Some((global, true)));
}

#[test]
fn the_private_directory_is_this_users_alone() {
    let directory = TempDir::new().unwrap();
    crate::settings::shared()
        .system
        .temp_dir
        .set(directory.path().to_string_lossy().into_owned());
    let made = crate::tempdir::private_dir().unwrap();
    assert_eq!(made.parent(), Some(directory.path()));
    assert_eq!(
        fs::metadata(&made).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::set_permissions(&made, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(crate::tempdir::private_dir().is_err());
}

// -- in the file manager -------------------------------------------------------

/// A working directory with `a.txt`, `b.txt` and a local `dn.mnu`, the
/// configuration and the temporary directory beside it.
fn place() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let root = fs::canonicalize(directory.path()).unwrap();
    let config = root.join("config").join("navigator");
    fs::create_dir_all(&config).unwrap();
    CONFIG_DIR.with(|cell| *cell.borrow_mut() = Some(config));
    fs::create_dir(root.join("tmp")).unwrap();
    crate::settings::shared()
        .system
        .temp_dir
        .set(root.join("tmp").to_string_lossy().into_owned());
    let work = root.join("work");
    fs::create_dir(&work).unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(work.join(name), name).unwrap();
    }
    fs::write(
        work.join("dn.mnu"),
        format!("{SAMPLE}>1 ~L~ist\n    cat %1\n"),
    )
    .unwrap();
    (directory, work)
}

fn shell_in(tree: &Tree) -> &Shell {
    tree.get::<Shell>(tree.root().unwrap()).unwrap()
}

fn console(tree: &Tree) -> &Console {
    tree.get::<Console>(shell_in(tree).console).unwrap()
}

/// What the console is asked to run is kept, not run.
fn capture() -> Action {
    Action::call(|context| *console(&context.tree).ran.borrow_mut() = Some(Vec::new()))
}

fn ran(tree: &Tree) -> Vec<String> {
    console(tree)
        .ran
        .borrow()
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|(command, _)| command)
        .collect()
}

fn popup(tree: &Tree) -> Option<WidgetId> {
    tree.modal()
        .filter(|&modal| tree.get::<PopupMenu>(modal).is_some())
}

fn captions(tree: &Tree, opened: WidgetId) -> Vec<String> {
    let menu_box = tree.find::<MenuBox>(opened).unwrap();
    menu_box
        .entries(tree)
        .into_iter()
        .map(|entry| {
            let text = tree
                .get::<MenuItem>(entry)
                .map(|item| item.text.get_untracked())
                .or_else(|| {
                    tree.get::<SubMenu>(entry)
                        .map(|menu| menu.text.get_untracked())
                });
            text.map_or_else(|| "-".to_string(), |text| parse_shortcut(&text).0)
        })
        .collect()
}

fn boxes(tree: &Tree) -> Vec<WidgetId> {
    PopupMenu::boxes(tree, popup(tree).unwrap())
}

fn to(name: &'static str) -> Action {
    Action::call(move |context| {
        let panel = context
            .tree
            .get::<Panel>(the_manager(&context.tree).left)
            .unwrap();
        let index = panel
            .entries()
            .iter()
            .position(|entry| entry.name == name)
            .unwrap();
        panel.cursor.set(index as i32);
    })
}

fn key(name: &str) -> Action {
    KeyEvent::new(name).into()
}

fn letter(char: char) -> Action {
    KeyEvent {
        char: Some(char),
        ..KeyEvent::new(char.to_string())
    }
    .into()
}

fn pause() -> Action {
    Action::call(|_| {})
}

fn up() -> Action {
    Action::until(|context| popup(&context.tree).is_some())
}

fn ran_something() -> Action {
    Action::until(|context| !ran(&context.tree).is_empty())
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

/// The script the one command run sources.
fn script_of(ran: &[String]) -> String {
    assert_eq!(ran.len(), 1, "{ran:?}");
    let path = ran[0].strip_prefix(". ").unwrap();
    fs::read_to_string(path.trim_matches('\'')).unwrap()
}

fn uid() -> u32 {
    // SAFETY: `getuid` has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[test]
fn f2_shows_the_local_menu_centred_and_enter_runs_the_item() {
    let (_directory, work) = place();
    let mut app = quiet_navigator(&work);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let commands = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            capture(),
            to("a.txt"),
            key("f2"),
            up(),
            record(&seen, |tree| {
                let id = popup(tree).unwrap();
                let popup = tree.get::<PopupMenu>(id).unwrap();
                let (width, height) = PopupMenu::measure(tree, popup.menu, tree.root());
                let screen = tree.frame(tree.root().unwrap());
                let centre = ((screen.width - width) / 2, (screen.height - height) / 2);
                (captions(tree, popup.menu_box.unwrap()), popup.at, centre)
            }),
            key("end"),
            key("up"),
            key("enter"),
            ran_something(),
            record(&commands, ran),
        ],
    )
    .unwrap();
    let (captions, at, centre) = seen.lock().unwrap()[0].clone();
    assert_eq!(
        captions,
        ["Windows", "-", "Format", "F5 Edit a.txt", "List"]
    );
    assert_eq!(at, centre);
    let tmp = work.parent().unwrap().join("tmp");
    assert_eq!(
        script_of(&commands.lock().unwrap()[0]),
        format!(
            "vi {}/a.txt\ncp {}/navigator-{}/active.lst {}/ %3 $HOME\n",
            work.display(),
            tmp.display(),
            uid(),
            work.display()
        )
    );
}

#[test]
fn percent_1_lists_the_tagged_names() {
    let (_directory, work) = place();
    let mut app = quiet_navigator(&work);
    let commands = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            capture(),
            Action::call(|context| {
                let tree = &context.tree;
                let left = tree.get::<Panel>(the_manager(tree).left).unwrap();
                left.marked.set(
                    ["a.txt", "b.txt"]
                        .iter()
                        .map(|name| name.to_string())
                        .collect(),
                );
            }),
            key("f2"),
            up(),
            letter('l'),
            ran_something(),
            record(&commands, ran),
        ],
    )
    .unwrap();
    let script = script_of(&commands.lock().unwrap()[0]);
    let listed = script.split_whitespace().nth(1).unwrap().to_string();
    assert_eq!(
        fs::read_to_string(listed)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["a.txt", "b.txt"]
    );
}

#[test]
fn a_submenu_opens_beside_and_its_item_asks_for_parameters() {
    let (_directory, work) = place();
    let mut app = quiet_navigator(&work);
    let opened = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let commands = Arc::new(Mutex::new(Vec::new()));
    let mut actions = vec![
        capture(),
        key("f2"),
        up(),
        letter('f'),
        pause(),
        record(&opened, |tree| {
            let boxes = boxes(tree);
            (boxes.len(), captions(tree, *boxes.last().unwrap()))
        }),
        letter('d'),
        Action::until(|context| {
            let tree = &context.tree;
            tree.modal()
                .and_then(|modal| tree.get::<MenuParamsDialog>(modal))
                .is_some()
        }),
        record(&asked, |tree| {
            let id = tree.modal().unwrap();
            let dialog = tree.get::<MenuParamsDialog>(id).unwrap();
            let title = tree
                .find::<Dialog>(id)
                .unwrap()
                .modal()
                .title
                .get_untracked();
            let value = tree
                .get::<Field>(dialog.entry)
                .unwrap()
                .value
                .get_untracked();
            (title, dialog.caption.get_untracked(), value)
        }),
        key("end"),
    ];
    actions.extend(" /q".chars().map(letter));
    actions.extend([key("enter"), ran_something(), record(&commands, ran)]);
    run_app(&mut app, actions).unwrap();
    assert_eq!(
        opened.lock().unwrap()[0],
        (2, vec!["1.44 Mb".to_string(), "Define...".to_string()])
    );
    assert_eq!(
        asked.lock().unwrap()[0],
        (
            "Menu Parameters".to_string(),
            "Format what".to_string(),
            "format a:".to_string()
        )
    );
    // %3 %4: the first two words typed.
    assert_eq!(script_of(&commands.lock().unwrap()[0]), "format a:\n");
}

#[test]
fn a_captions_f_key_chooses_its_item() {
    let (_directory, work) = place();
    let mut app = quiet_navigator(&work);
    let commands = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            capture(),
            to("b.txt"),
            key("f2"),
            up(),
            key("f5"),
            ran_something(),
            record(&commands, ran),
        ],
    )
    .unwrap();
    let script = script_of(&commands.lock().unwrap()[0]);
    assert!(
        script.starts_with(&format!("vi {}/b.txt\n", work.display())),
        "{script}"
    );
}

fn front_editor(tree: &Tree) -> Option<PathBuf> {
    let desktop = tree.get::<Desktop>(shell_in(tree).desktop)?;
    let window = tree.get::<EditWindow>(desktop.active_window.get_untracked()?)?;
    tree.get::<FileEditor>(window.editor)?.path.get_untracked()
}

#[test]
fn f2_in_the_box_changes_to_the_global_menu_and_f4_edits_it() {
    let (_directory, work) = place();
    let global = work.parent().unwrap().join("config/navigator/dn.mnu");
    fs::write(&global, ">1 ~G~lobal thing\n    true\n").unwrap();
    let mut app = quiet_navigator(&work);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            key("f2"),
            up(),
            key("f2"),
            Action::until(|context| {
                let tree = &context.tree;
                popup(tree).is_some_and(|id| {
                    let first = tree.get::<PopupMenu>(id).unwrap().menu_box;
                    first.is_some_and(|first| captions(tree, first) == ["Global thing"])
                })
            }),
            key("f4"),
            Action::until(|context| front_editor(&context.tree).is_some()),
            record(&seen, front_editor),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], Some(global));
}

#[test]
fn no_menu_anywhere_says_so() {
    let (_directory, work) = place();
    fs::remove_file(work.join("dn.mnu")).unwrap();
    let mut app = quiet_navigator(&work);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            key("f2"),
            Action::until(|context| context.tree.modal().is_some()),
            record(&seen, |tree| {
                let modal = tree.modal().unwrap();
                tree.get::<Dialog>(modal).unwrap().prompt.get_untracked()
            }),
            key("enter"),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], "File dn.mnu not found");
}

#[test]
fn escape_runs_nothing() {
    let (_directory, work) = place();
    let mut app = quiet_navigator(&work);
    let commands = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            capture(),
            key("f2"),
            up(),
            key("escape"),
            pause(),
            record(&commands, |tree| (ran(tree), popup(tree).is_none())),
        ],
    )
    .unwrap();
    assert_eq!(commands.lock().unwrap()[0], (Vec::new(), true));
}

// Beyond Python's: mutations showed these uncaught.

#[test]
fn dot_dot_has_no_extension_and_titles_lose_their_leading_blanks() {
    let side = Side::of(Path::new("/"), Some(".."), "-");
    assert_eq!((side.name.as_str(), side.extension.as_str()), ("..", ""));
    let read = menu(">1 x\n  <   Spaced\n  true\n");
    assert_eq!(read.commands(&read.items[0]).title, "Spaced");
}

#[test]
fn f10_to_f12_are_keys_and_f13_is_not() {
    let read = menu(">1 F1 a\n>1 F12 b\n>1 f10 c\n>1 F13 d\n>1 F0 e\n");
    let keys: Vec<Option<String>> = read.items.iter().map(|entry| entry.fkey()).collect();
    assert_eq!(
        keys,
        [
            Some("f1".into()),
            Some("f12".into()),
            Some("f10".into()),
            None,
            None
        ]
    );
}

#[test]
fn an_item_without_a_caption_but_with_items_under_it_is_no_line() {
    let read = menu(">1\n>2 inner\n");
    assert!(!read.items[0].is_line());
}

/// What `%2` is when the passive panel is hidden: `-`, as DN's for none.
#[test]
fn a_hidden_passive_panel_has_no_list() {
    let (_directory, work) = place();
    fs::write(work.join("dn.mnu"), ">1 ~P~assive\n    echo %2 $.$\n").unwrap();
    let mut app = quiet_navigator(&work);
    let commands = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            capture(),
            KeyEvent {
                ctrl: true,
                ..KeyEvent::new("f2")
            }
            .into(),
            pause(),
            key("f2"),
            up(),
            letter('p'),
            ran_something(),
            record(&commands, ran),
        ],
    )
    .unwrap();
    assert_eq!(script_of(&commands.lock().unwrap()[0]), "echo - \n");
}

#[test]
fn the_first_of_two_items_on_one_f_key_has_it() {
    let (_directory, work) = place();
    fs::write(
        work.join("dn.mnu"),
        ">1 F5 first\n    one\n>1 F5 second\n    two\n",
    )
    .unwrap();
    let mut app = quiet_navigator(&work);
    let commands = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            capture(),
            key("f2"),
            up(),
            key("f5"),
            ran_something(),
            record(&commands, ran),
        ],
    )
    .unwrap();
    assert_eq!(script_of(&commands.lock().unwrap()[0]), "one\n");
}

#[test]
fn f2_in_the_global_menu_goes_back_to_the_local_one() {
    let (_directory, work) = place();
    let global = work.parent().unwrap().join("config/navigator/dn.mnu");
    fs::write(&global, ">1 ~G~lobal thing\n    true\n").unwrap();
    let mut app = quiet_navigator(&work);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let first = |tree: &Tree| {
        let id = popup(tree)?;
        let opened = tree.get::<PopupMenu>(id)?.menu_box?;
        captions(tree, opened).first().cloned()
    };
    run_app(
        &mut app,
        vec![
            key("f2"),
            up(),
            key("f2"),
            Action::until(move |context| first(&context.tree).as_deref() == Some("Global thing")),
            key("f2"),
            Action::until(move |context| first(&context.tree).as_deref() == Some("Windows")),
            record(&seen, move |tree| first(tree)),
            key("escape"),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0].as_deref(), Some("Windows"));
}

#[test]
fn an_item_leaves_the_command_line_and_its_history_alone() {
    use crate::widgets::shell::command_line::CommandLine;
    use crate::widgets::shell::command_line::command_line::HISTORY_ID;

    let (_directory, work) = place();
    let mut app = quiet_navigator(&work);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            capture(),
            Action::call(|context| {
                let tree = &context.tree;
                let line = shell_in(tree).command_line;
                tree.get::<CommandLine>(line)
                    .unwrap()
                    .type_text("half typed");
            }),
            key("f2"),
            up(),
            letter('w'),
            ran_something(),
            record(&seen, |tree| {
                let line = shell_in(tree).command_line;
                let history = navml::history::shared().borrow().entries(HISTORY_ID);
                (tree.get::<CommandLine>(line).unwrap().value(), history)
            }),
        ],
    )
    .unwrap();
    let (line, history) = seen.lock().unwrap()[0].clone();
    assert_eq!(line, "half typed");
    assert!(history.is_empty(), "{history:?}");
}

#[test]
fn editing_the_local_menu_from_the_console_puts_the_console_away() {
    let (_directory, work) = place();
    let mut app = quiet_navigator(&work);
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_app(
        &mut app,
        vec![
            KeyEvent {
                ctrl: true,
                ..KeyEvent::new("o")
            }
            .into(),
            pause(),
            Action::call(|context| {
                let origin = context.tree.origin().unwrap();
                context
                    .tree
                    .emit_soon(origin, crate::widgets::shell::commands::LocalMenuFileEdit);
            }),
            Action::until(|context| front_editor(&context.tree).is_some()),
            record(&seen, |tree| {
                (
                    front_editor(tree),
                    shell_in(tree).console_visible.get_untracked(),
                )
            }),
        ],
    )
    .unwrap();
    assert_eq!(seen.lock().unwrap()[0], (Some(work.join("dn.mnu")), false));
}
