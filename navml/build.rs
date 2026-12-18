//! Generate the markup halves into `OUT_DIR`.
//!
//! Every `.nml` under `src` becomes `<stem>_nml.rs` at the same relative
//! path, which the module beside it `include!`s.  The test fixtures under
//! `tests/markup` import `navml` as any crate would, so they are generated
//! into `OUT_DIR/tests` with `::navml` spelling the library.

use std::env;
use std::path::{Path, PathBuf};
use std::process::exit;

use navml_build::build::generate_directory;
use navml_build::resolve::Root;

fn main() {
    let manifest =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let source = manifest.join("src");
    let fixtures = manifest.join("tests").join("markup");
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=tests/markup");
    // Where the components' `.nml` and `.rs` are, for the build script of a
    // crate whose markup uses them: it arrives there as `DEP_NAVML_SRC`.
    println!("cargo::metadata=src={}", source.display());

    run(
        &source,
        &out,
        vec![Root::new(&["crate", "navml"], &source, "crate")],
    );
    if fixtures.is_dir() {
        run(
            &fixtures,
            &out.join("tests"),
            vec![
                Root::new(&["navml"], &source, "::navml"),
                Root::new(&["crate"], &fixtures, "crate"),
            ],
        );
    }
}

fn run(source: &Path, out: &Path, roots: Vec<Root>) {
    if let Err(error) = generate_directory(source, out, roots) {
        eprintln!("error: {error}");
        exit(1);
    }
}
