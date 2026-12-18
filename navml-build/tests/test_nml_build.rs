//! Building a directory of documents.
//!
//! Python's `tests/test_nml_build.py`: `build.rs`, in a throwaway crate
//! directory.  Python's `--check` and its report, the command and its exit
//! codes, and the refusal to overwrite a file navml did not write have no
//! counterpart: Rust generates into `OUT_DIR` at every build, which nothing
//! else writes and nothing checks in, so there is nothing to drift.

use std::path::{Path, PathBuf};

use navml_build::build::{discover, generate_directory, order};
use navml_build::generator::MARKER;
use navml_build::resolve::{Resolver, Root};

/// A throwaway crate's `src` and an `OUT_DIR` beside it.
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
            "widgets/button_nml.rs",
            "widgets/dialog_nml.rs",
            "widgets/field_nml.rs",
            "widgets/framed_button_nml.rs",
            "widgets/label_nml.rs",
        ]
    );
}

/// The application's screens are a component package too: a test that built
/// only navml's would pass while `manager.nml` broke.
#[test]
fn the_application_s_components_build() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../navigator/src");
    let out = tempfile::tempdir().unwrap();
    let written = generate_directory(
        &source,
        out.path(),
        vec![Root::new(&["crate"], &source, "crate")],
    )
    .unwrap();
    assert_eq!(names(&written, out.path()), ["widgets/manager_nml.rs"]);
}
