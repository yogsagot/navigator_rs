//! Building a directory of documents.
//!
//! Python's `tests/test_nml_build.py`: `build.rs`, in a throwaway crate
//! directory.  Python's `--check` and its report, the command and its exit
//! codes, and the refusal to overwrite a file navml did not write have no
//! counterpart: Rust generates into `OUT_DIR` at every build, which nothing
//! else writes and nothing checks in, so there is nothing to drift.

use std::path::{Path, PathBuf};

use navml_build::build::{compile_document, discover, generate_directory, order};
use navml_build::generator::MARKER;
use navml_build::resolve::{Resolver, Root};

/// A throwaway crate's `src` and an `OUT_DIR` beside it.
///
/// Its documents sit **flat** unless a test says otherwise.  The repository
/// puts each component in a directory of its own, but the flat shape -- a
/// component's files straight in its parent module -- is still legal, and
/// the tests written on this fixture are what keep exercising it; the nested
/// shape has a section of its own below.
struct Crate {
    directory: tempfile::TempDir,
}

impl Crate {
    fn new() -> Crate {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("src")).unwrap();
        Crate { directory }
    }

    fn source(&self) -> PathBuf {
        self.directory.path().join("src")
    }

    fn out(&self) -> PathBuf {
        self.directory.path().join("out")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.source().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn roots(&self) -> Vec<Root> {
        vec![Root::new(&["crate"], self.source(), "crate")]
    }

    fn build(&self) -> Result<Vec<PathBuf>, navml_build::MarkupError> {
        generate_directory(&self.source(), &self.out(), self.roots())
    }

    fn generated(&self, name: &str) -> String {
        std::fs::read_to_string(self.out().join(name)).unwrap()
    }
}

fn names(paths: &[PathBuf], base: &Path) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.strip_prefix(base).unwrap().display().to_string())
        .collect()
}

// -- finding and ordering ----------------------------------------------------

#[test]
fn a_directory_is_searched_for_documents() {
    let krate = Crate::new();
    krate.write("two.nml", "Two:\n");
    krate.write("one.nml", "One:\n");
    krate.write("widgets/three.nml", "Three:\n");
    krate.write("notes.txt", "");
    let found = discover(&krate.source()).unwrap();
    assert_eq!(
        names(&found, &krate.source()),
        ["one.nml", "two.nml", "widgets/three.nml"]
    );
}

#[test]
fn a_document_is_built_after_the_ones_it_imports() {
    let krate = Crate::new();
    krate.write("outer.nml", "use crate::inner::Inner;\n\nOuter:\n");
    krate.write("inner.nml", "Inner:\n");
    let resolver = Resolver::new(krate.roots());
    let ordered = order(&discover(&krate.source()).unwrap(), &resolver).unwrap();
    assert_eq!(names(&ordered, &krate.source()), ["inner.nml", "outer.nml"]);
}

/// A re-export is followed, which is how `navml::widgets::Button` is found.
#[test]
fn an_import_through_a_re_export_orders_too() {
    let krate = Crate::new();
    krate.write("a.nml", "use crate::widgets::Z;\n\nA:\n");
    krate.write("widgets/mod.rs", "pub mod z;\npub use z::Z;\n");
    krate.write("widgets/z.nml", "Z:\n");
    let resolver = Resolver::new(krate.roots());
    let ordered = order(&discover(&krate.source()).unwrap(), &resolver).unwrap();
    assert_eq!(names(&ordered, &krate.source()), ["widgets/z.nml", "a.nml"]);
}

#[test]
fn two_documents_importing_each_other_are_an_error() {
    let krate = Crate::new();
    krate.write("a.nml", "use crate::b::B;\n\nA:\n");
    krate.write("b.nml", "use crate::a::A;\n\nB:\n");
    let resolver = Resolver::new(krate.roots());
    let error = order(&discover(&krate.source()).unwrap(), &resolver).unwrap_err();
    assert!(
        error.message.contains("import each other: a.nml, b.nml"),
        "{error}"
    );
}

// -- a cold build ------------------------------------------------------------

#[test]
fn a_build_writes_each_half_at_its_relative_path() {
    let krate = Crate::new();
    krate.write("one.nml", "One:\n    property text: \"\"\n");
    krate.write("widgets/two.nml", "Two:\n");
    let written = krate.build().unwrap();
    assert_eq!(
        names(&written, &krate.out()),
        ["one_nml.rs", "widgets/two_nml.rs"]
    );
    assert!(krate.generated("one_nml.rs").starts_with(MARKER));
}

/// Python's reason for the order; here it is what the reading resolves.
#[test]
fn a_document_compiles_against_one_beside_it() {
    let krate = Crate::new();
    krate.write("inner.nml", "Inner:\n    property text: \"\"\n");
    krate.write(
        "outer.nml",
        "use crate::inner::Inner;\n\n\
         Outer:\n    property caption: \"hi\"\n\n    Inner:\n        id: a\n        text: parent.caption\n",
    );
    krate.build().unwrap();
    let outer = krate.generated("outer_nml.rs");
    assert!(
        outer.contains("let a = Inner::insert(tree, ::navkit::Frame::default());"),
        "{outer}"
    );
    assert!(
        outer.contains("let _a_text = tree.get::<Inner>(a).expect(\"an Inner\").text;"),
        "{outer}"
    );
    assert!(
        outer.contains("_a_text.bind(move || caption.get());"),
        "{outer}"
    );
}

/// A file whose content did not change keeps its time, so cargo does not
/// recompile the crate that includes it.
#[test]
fn building_twice_rewrites_nothing() {
    let krate = Crate::new();
    krate.write("one.nml", "One:\n");
    krate.build().unwrap();
    let path = krate.out().join("one_nml.rs");
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    krate.build().unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );
}

#[test]
fn a_changed_document_is_rewritten() {
    let krate = Crate::new();
    krate.write("one.nml", "One:\n    property text: \"\"\n");
    krate.build().unwrap();
    krate.write("one.nml", "One:\n    property text: \"changed\"\n");
    krate.build().unwrap();
    assert!(krate.generated("one_nml.rs").contains("\"changed\""));
}

#[test]
fn an_interrupted_build_leaves_nothing_behind() {
    let krate = Crate::new();
    krate.write("one.nml", "One:\n");
    krate.build().unwrap();
    let leftovers: Vec<_> = std::fs::read_dir(krate.out())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with("navml-new")
        })
        .collect();
    assert!(leftovers.is_empty());
}

/// A document that moved leaves nothing at its old path: `OUT_DIR` outlives
/// the move, and a stale half there is found by whatever walks it.  Its
/// emptied directory goes too.
#[test]
fn a_moved_document_leaves_no_generated_half_behind() {
    let krate = Crate::new();
    krate.write("widgets/one/one.nml", "One:\n");
    krate.build().unwrap();
    assert!(krate.out().join("widgets/one/one_nml.rs").exists());
    std::fs::remove_dir_all(krate.source().join("widgets/one")).unwrap();
    krate.write("widgets/group/one/one.nml", "One:\n");
    krate.build().unwrap();
    assert!(krate.out().join("widgets/group/one/one_nml.rs").exists());
    assert!(!krate.out().join("widgets/one").exists());
}

/// Only what the generator wrote is removed: a file without its marker
/// stays, whatever its name.
#[test]
fn a_file_the_generator_did_not_write_is_kept() {
    let krate = Crate::new();
    krate.write("one.nml", "One:\n");
    std::fs::create_dir_all(krate.out()).unwrap();
    let foreign = krate.out().join("theirs_nml.rs");
    std::fs::write(&foreign, "// hand-written\n").unwrap();
    krate.build().unwrap();
    assert!(foreign.exists());
}

/// Two calls may share a tree -- navml generates its test fixtures into
/// `out/tests`, inside the library's own `out` -- and neither removes what
/// the other wrote, in either order.
#[test]
fn a_nested_build_s_output_is_left_to_it() {
    let krate = Crate::new();
    krate.write("one.nml", "One:\n");
    let fixtures = krate.directory.path().join("fixtures");
    std::fs::create_dir(&fixtures).unwrap();
    std::fs::write(fixtures.join("two.nml"), "Two:\n").unwrap();
    let nested = || {
        generate_directory(
            &fixtures,
            &krate.out().join("tests"),
            vec![Root::new(&["crate"], &fixtures, "crate")],
        )
        .unwrap()
    };
    krate.build().unwrap();
    nested();
    krate.build().unwrap();
    assert!(krate.out().join("tests/two_nml.rs").exists());
    nested();
    assert!(krate.out().join("one_nml.rs").exists());
}

/// What a `build.rs` prints and cargo shows: one line, naming the document.
#[test]
fn a_broken_document_is_reported_in_one_line() {
    let krate = Crate::new();
    krate.write("one.nml", "One:\n    Missing:\n        id: a\n");
    let error = krate.build().unwrap_err().to_string();
    assert_eq!(error.lines().count(), 1);
    assert!(
        error.starts_with("one.nml:2: Missing is not imported"),
        "{error}"
    );
}

// -- the components this repository ships ------------------------------------

/// The library builds from a cold `OUT_DIR`, as its own build script does.
#[test]
fn the_shipped_components_build() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../navml/src");
    let out = tempfile::tempdir().unwrap();
    let written = generate_directory(
        &source,
        out.path(),
        vec![Root::new(&["crate", "navml"], &source, "crate")],
    )
    .unwrap();
    let mut written = names(&written, out.path());
    written.sort();
    assert_eq!(
        written,
        [
            "models/history_entry/history_entry_nml.rs",
            "widgets/dialog/button/button_nml.rs",
            "widgets/dialog/choice_field/choice_field_nml.rs",
            "widgets/dialog/date_field/date_field_nml.rs",
            "widgets/dialog/dialog/dialog_nml.rs",
            "widgets/dialog/field/field_nml.rs",
            "widgets/dialog/file_dialog/file_dialog_nml.rs",
            "widgets/dialog/input_line/input_line_nml.rs",
            "widgets/dialog/label/label_nml.rs",
            "widgets/dialog/list_viewer/list_viewer_nml.rs",
            "widgets/dialog/masked_field/masked_field_nml.rs",
            "widgets/dialog/modal/modal_nml.rs",
            "widgets/dialog/scroll_bar/scroll_bar_nml.rs",
            "widgets/dialog/static_text/static_text_nml.rs",
            "widgets/dialog/time_field/time_field_nml.rs",
            "widgets/window/window_nml.rs",
            "widgets/window_manager/window_manager_nml.rs",
        ]
    );
}

/// The application's screens are a component package too: a test that built
/// only navml's would pass while `manager.nml` broke.  With navml's as a
/// second root, as nav's build script gives it, since `MkdirDialog` derives
/// from navml's `Dialog`.
#[test]
fn the_application_s_components_build() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../navigator/src");
    let navml = Path::new(env!("CARGO_MANIFEST_DIR")).join("../navml/src");
    let out = tempfile::tempdir().unwrap();
    let written = generate_directory(
        &source,
        out.path(),
        vec![
            Root::new(&["crate"], &source, "crate"),
            Root::new(&["navml"], &navml, "::navml"),
        ],
    )
    .unwrap();
    let mut written = names(&written, out.path());
    written.sort();
    assert_eq!(
        written,
        [
            "models/bookmark/bookmark_nml.rs",
            "models/edit_record/edit_record_nml.rs",
            "models/marker/marker_nml.rs",
            "models/view_record/view_record_nml.rs",
            "widgets/about_dialog/about_dialog_nml.rs",
            "widgets/editor/edit_file_dialog/edit_file_dialog_nml.rs",
            "widgets/editor/edit_window/edit_window_nml.rs",
            "widgets/editor/find_dialog/find_dialog_nml.rs",
            "widgets/editor/goto_line_dialog/goto_line_dialog_nml.rs",
            "widgets/editor/margins_dialog/margins_dialog_nml.rs",
            "widgets/editor/replace_query/replace_query_nml.rs",
            "widgets/file_ops/attr_dialog/attr_dialog_nml.rs",
            "widgets/file_ops/copy_dialog/copy_dialog_nml.rs",
            "widgets/file_ops/copy_progress/copy_progress_nml.rs",
            "widgets/file_ops/delete_dialog/delete_dialog_nml.rs",
            "widgets/file_ops/delete_progress/delete_progress_nml.rs",
            "widgets/file_ops/erase_query/erase_query_nml.rs",
            "widgets/file_ops/link_dialog/link_dialog_nml.rs",
            "widgets/file_ops/mkdir_dialog/mkdir_dialog_nml.rs",
            "widgets/file_ops/overwrite_query/overwrite_query_nml.rs",
            "widgets/file_ops/write_win/write_win_nml.rs",
            "widgets/manager/advanced_search_dialog/advanced_search_dialog_nml.rs",
            "widgets/manager/bookmark_label_dialog/bookmark_label_dialog_nml.rs",
            "widgets/manager/compare_dialog/compare_dialog_nml.rs",
            "widgets/manager/find_file_dialog/find_file_dialog_nml.rs",
            "widgets/manager/find_progress/find_progress_nml.rs",
            "widgets/manager/make_list_dialog/make_list_dialog_nml.rs",
            "widgets/manager/manager/manager_nml.rs",
            "widgets/manager/panel_setup_dialog/panel_setup_dialog_nml.rs",
            "widgets/manager/select_dialog/select_dialog_nml.rs",
            "widgets/setup/confirmations_dialog/confirmations_dialog_nml.rs",
            "widgets/setup/drive_info_dialog/drive_info_dialog_nml.rs",
            "widgets/setup/editor_defaults_dialog/editor_defaults_dialog_nml.rs",
            "widgets/setup/fm_defaults_dialog/fm_defaults_dialog_nml.rs",
            "widgets/setup/fm_setup_dialog/fm_setup_dialog_nml.rs",
            "widgets/setup/interface_dialog/interface_dialog_nml.rs",
            "widgets/setup/startup_dialog/startup_dialog_nml.rs",
            "widgets/setup/system_setup_dialog/system_setup_dialog_nml.rs",
            "widgets/shell/ascii_chart/ascii_chart_nml.rs",
            "widgets/shell/calculator_window/calculator_window_nml.rs",
            "widgets/shell/clock/clock_nml.rs",
            "widgets/shell/exit_dialog/exit_dialog_nml.rs",
            "widgets/shell/file_history_dialog/file_history_dialog_nml.rs",
            "widgets/shell/main_menu/main_menu_nml.rs",
            "widgets/shell/menu_params_dialog/menu_params_dialog_nml.rs",
            "widgets/shell/shell/shell_nml.rs",
            "widgets/tree/change_dir_dialog/change_dir_dialog_nml.rs",
            "widgets/tree/tree_window/tree_window_nml.rs",
            "widgets/viewer/file_window/file_window_nml.rs",
            "widgets/viewer/goto_dialog/goto_dialog_nml.rs",
            "widgets/viewer/quick_viewer/quick_viewer_nml.rs",
            "widgets/viewer/search_progress/search_progress_nml.rs",
            "widgets/viewer/viewer_find_dialog/viewer_find_dialog_nml.rs",
        ]
    );
}

// -- a component is a directory ----------------------------------------------

impl Crate {
    /// One component in a directory of its own, `widgets/<stem>/<stem>.nml`,
    /// whose `mod.rs` re-exports `name` -- the shape the repository uses, so
    /// the document is `crate::widgets::<stem>::<stem>` while everything that
    /// wants it writes `use crate::widgets::<stem>::<name>`.
    fn write_nested(&self, stem: &str, name: &str, markup: &str) {
        self.write(
            &format!("widgets/{stem}/mod.rs"),
            &format!("pub mod {stem};\npub use {stem}::{name};\n"),
        );
        self.write(&format!("widgets/{stem}/{stem}.nml"), markup);
    }
}

/// The public name, which is the directory -- not the module inside it.
///
/// A document writes `use crate::widgets::base::Base`; the document it names
/// is `widgets/base/base.nml`.  Python keyed its graph on only the second and
/// every edge vanished, falling back on the alphabet with no error -- so the
/// names here make the alphabet the *wrong* answer.
#[test]
fn a_component_directory_is_ordered_by_the_name_it_is_imported_by() {
    let krate = Crate::new();
    krate.write("widgets/mod.rs", "pub mod apex;\npub mod base;\n");
    krate.write_nested("base", "Base", "Base:\n");
    krate.write_nested("apex", "Apex", "use crate::widgets::base::Base;\n\nApex:\n");
    let resolver = Resolver::new(krate.roots());
    let ordered = order(&discover(&krate.source()).unwrap(), &resolver).unwrap();
    assert_eq!(
        names(&ordered, &krate.source()),
        ["widgets/base/base.nml", "widgets/apex/apex.nml"]
    );
}

/// The same build as the flat one, one module deeper: `apex` reads what
/// `base` declares through the re-export, and each half lands in its own
/// directory under `OUT_DIR`.
#[test]
fn a_build_of_nested_components_reads_through_the_re_export() {
    let krate = Crate::new();
    krate.write("widgets/mod.rs", "pub mod apex;\npub mod base;\n");
    krate.write_nested("base", "Base", "Base:\n    property text: \"\"\n");
    krate.write_nested(
        "apex",
        "Apex",
        "use crate::widgets::base::Base;\n\n\
         Apex:\n    property caption: \"hi\"\n\n\
         \x20   Base:\n        id: a\n        text: parent.caption\n",
    );
    let written = krate.build().unwrap();
    assert_eq!(
        names(&written, &krate.out()),
        ["widgets/base/base_nml.rs", "widgets/apex/apex_nml.rs"]
    );
    let apex = krate.generated("widgets/apex/apex_nml.rs");
    assert!(
        apex.contains("_a_text.bind(move || caption.get())"),
        "{apex}"
    );
}

/// Python had to evict the component's package from `sys.modules`, or a
/// second build in one process resolved against the class from before it.
/// Nothing here outlives a build -- each makes its own `Resolver` -- and this
/// holds that to a second build seeing what the first did not.
#[test]
fn a_rebuild_reads_the_component_as_it_now_is() {
    let krate = Crate::new();
    krate.write("widgets/mod.rs", "pub mod inner;\n");
    krate.write(
        "user.nml",
        "use crate::widgets::inner::Inner;\n\nUser:\n    Inner:\n        later: 2\n",
    );
    krate.write_nested("inner", "Inner", "Inner:\n    property text: \"\"\n");
    let error = krate.build().unwrap_err().to_string();
    assert!(error.contains("later"), "{error}");
    krate.write_nested(
        "inner",
        "Inner",
        "Inner:\n    property text: \"\"\n    property later: 1\n",
    );
    krate.build().unwrap();
    let user = krate.generated("user_nml.rs");
    assert!(user.contains("_later.set(2);"), "{user}");
}

/// **A component is a module, never a directory.**
///
/// A stale flat `leaf.nml` left beside a `leaf/` directory -- an untracked
/// copy, or one a move left behind -- would otherwise be what
/// `use crate::widgets::leaf::Leaf` resolves to, silently.  It is not read:
/// the import goes through `leaf/mod.rs` to the document inside.
#[test]
fn a_flat_document_beside_a_component_directory_is_never_read() {
    let krate = Crate::new();
    krate.write("widgets/mod.rs", "pub mod leaf;\n");
    krate.write("widgets/leaf.nml", "Leaf:\n    property old: 1\n");
    krate.write_nested("leaf", "Leaf", "Leaf:\n    property new: 1\n");
    let resolver = Resolver::new(krate.roots());
    let user = krate.source().join("user.nml");
    krate.write(
        "user.nml",
        "use crate::widgets::leaf::Leaf;\n\nUser:\n    Leaf:\n        new: 2\n",
    );
    compile_document(&user, &resolver).unwrap();
    krate.write(
        "user.nml",
        "use crate::widgets::leaf::Leaf;\n\nUser:\n    Leaf:\n        old: 2\n",
    );
    let resolver = Resolver::new(krate.roots());
    let error = compile_document(&user, &resolver).unwrap_err().to_string();
    assert!(error.contains("old"), "{error}");
}

/// Every directory under either component library is a component: a
/// `mod.rs`, and a `.rs` or `.nml` repeating the directory's name -- with no
/// flat file of that name left beside it.  Or a **group** (navml's `layout/`,
/// Python's `navml/widgets/layout`): a `mod.rs` and no file of its own name,
/// whose directories are held to the same rule.
///
/// Without the `mod.rs` the failure is quiet: rustc never compiles the
/// directory, navml-build still generates its markup, and the symptom is an
/// unresolved import far from here.
#[test]
fn every_component_directory_is_a_module() {
    fn components(library: &Path) -> usize {
        let mut count = 0;
        for entry in std::fs::read_dir(library).unwrap() {
            let directory = entry.unwrap().path();
            if !directory.is_dir() {
                continue;
            }
            let stem = directory.file_name().unwrap().to_str().unwrap();
            let shown = directory.display();
            assert!(directory.join("mod.rs").exists(), "{shown} has no mod.rs");
            for suffix in [".rs", ".nml"] {
                let flat = library.join(format!("{stem}{suffix}"));
                assert!(!flat.exists(), "{} beside {shown}", flat.display());
            }
            let is_component = directory.join(format!("{stem}.rs")).exists()
                || directory.join(format!("{stem}.nml")).exists();
            if is_component {
                count += 1;
            } else {
                let inside = components(&directory);
                assert!(inside > 0, "{shown} holds no {stem}.rs or {stem}.nml");
                count += inside;
            }
        }
        count
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for library in ["navml/src/widgets", "navigator/src/widgets"] {
        let library = workspace.join(library);
        assert!(components(&library) > 0, "{}", library.display());
    }
}
