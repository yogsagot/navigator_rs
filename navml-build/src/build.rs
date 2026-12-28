//! Building a directory of documents, from a `build.rs`.
//!
//! Python's `navml/build.py` and `python -m navml build`, which regenerate
//! `<stem>_nml.py` beside every document and, with `--check`, report the ones
//! that drifted.  Rust generates into `OUT_DIR` at every build, so nothing can
//! drift and there is no `--check`; a crate's `build.rs` calls
//! [`generate_directory`] and `include!`s what it wrote:
//!
//! ```text
//! // build.rs
//! let source = Path::new(&env::var("CARGO_MANIFEST_DIR")?).join("src");
//! let roots = vec![Root::new(&["crate", "navml"], &source, "crate")];
//! navml_build::build::generate_directory(&source, Path::new(&env::var("OUT_DIR")?), roots)?;
//!
//! // src/widgets/dialog/button/button.rs
//! mod button_nml {
//!     include!(concat!(env!("OUT_DIR"), "/widgets/dialog/button/button_nml.rs"));
//! }
//! ```
//!
//! **Documents are generated in the order their imports describe**, and two
//! documents importing each other are refused rather than resolved, as in
//! Python.  Python needs the order because a cold build imports what it just
//! wrote; Rust reads markup rather than generated code, so the order is not
//! what makes a build work -- it is kept for the refusal, and so that the
//! first error a broken build reports is the one nearest the leaves.
//!
//! A file is replaced only when its content changes, and by a rename, so an
//! interrupted build never leaves half of one behind and an unchanged one
//! does not make cargo recompile the crate.
//!
//! **What no document generates any more is removed.**  Python's generated
//! halves are checked in beside their markup, so moving a component moves
//! them; here they live in `OUT_DIR`, which outlives a move, and a half left
//! at the old path would be read by anything that walks the directory.  So
//! [`generate_directory`] deletes every `*_nml.rs` under its `out` that
//! starts with the generator's marker and that it did not write this time --
//! never a file the generator did not write, and never one in a directory
//! another call owns: each call marks its `out` with a `.navml-out` file, and
//! the walk stays out of a nested one (navml writes its test fixtures into
//! `out/tests`, inside the library's `out`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::checks::check;
use crate::errors::MarkupError;
use crate::generator::{MARKER, generate};
use crate::model::{generate_model, is_model, resolve_model};
use crate::parser::{imports_of, parse_file};
use crate::resolve::{Resolver, Root};

/// Every `.nml` under `directory`, sorted.
pub fn discover(directory: &Path) -> Result<Vec<PathBuf>, MarkupError> {
    let mut found = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = std::fs::read_dir(&current).map_err(|error| {
            MarkupError::new(error.to_string(), 0, &current.display().to_string())
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "nml") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// `documents`, each after the ones it imports.
///
/// The edges come from the import block alone, read by
/// [`imports_of`], which stops at the root block.
pub fn order(documents: &[PathBuf], resolver: &Resolver) -> Result<Vec<PathBuf>, MarkupError> {
    let known: BTreeSet<&PathBuf> = documents.iter().collect();
    let mut edges: BTreeMap<PathBuf, BTreeSet<PathBuf>> = BTreeMap::new();
    for path in documents {
        let mut needs = BTreeSet::new();
        for line in imports_of(path)? {
            for (_, full) in &line.paths {
                if let Some(needed) = resolver.document_for(full, path)
                    && needed != *path
                    && known.contains(&needed)
                {
                    needs.insert(needed);
                }
            }
        }
        edges.insert(path.clone(), needs);
    }
    let mut ordered = Vec::new();
    while !edges.is_empty() {
        let ready: Vec<PathBuf> = edges
            .iter()
            .filter(|(_, needs)| needs.iter().all(|need| !edges.contains_key(need)))
            .map(|(path, _)| path.clone())
            .collect();
        if ready.is_empty() {
            let names: Vec<String> = edges.keys().map(|path| file_name(path)).collect();
            let first = names.first().cloned().unwrap_or_default();
            return Err(MarkupError::new(
                format!("these documents import each other: {}", names.join(", ")),
                1,
                &first,
            ));
        }
        for path in ready {
            edges.remove(&path);
            ordered.push(path);
        }
    }
    Ok(ordered)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The Rust the document at `path` becomes: parsed, resolved, checked and
/// generated -- or, for a model, checked by [`crate::model`] and written.
pub fn compile_document(path: &Path, resolver: &Resolver) -> Result<String, MarkupError> {
    let document = parse_file(path)?;
    if is_model(&document) {
        return Ok(generate_model(&resolve_model(&document)?));
    }
    let resolved = resolver.resolve(&document, path)?;
    let live = resolver.live();
    check(&resolved, &live)?;
    generate(&resolved, &live)
}

/// Generate every document under `source` into `out`, at the same relative
/// path, as `<stem>_nml.rs`.  Returns what it wrote, changed or not.
pub fn generate_directory(
    source: &Path,
    out: &Path,
    roots: Vec<Root>,
) -> Result<Vec<PathBuf>, MarkupError> {
    let resolver = Resolver::new(roots);
    let documents = order(&discover(source)?, &resolver)?;
    let mut written = Vec::new();
    for path in documents {
        let content = compile_document(&path, &resolver)?;
        let relative = path.strip_prefix(source).unwrap_or(&path);
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let target = out
            .join(relative.parent().unwrap_or(Path::new("")))
            .join(format!("{stem}_nml.rs"));
        write_if_changed(&target, &content)
            .map_err(|error| MarkupError::new(error.to_string(), 0, &file_name(&target)))?;
        written.push(target);
    }
    let failed = |error: std::io::Error| MarkupError::new(error.to_string(), 0, OUT_MARKER);
    write_if_changed(&out.join(OUT_MARKER), "").map_err(failed)?;
    prune(out, &written, true).map_err(failed)?;
    Ok(written)
}

/// The file that says a directory is one [`generate_directory`] call's `out`.
pub const OUT_MARKER: &str = ".navml-out";

/// Remove what the generator wrote under `directory` and did not write this
/// time (see the module documentation), and any directory that leaves empty.
fn prune(directory: &Path, written: &[PathBuf], is_own: bool) -> std::io::Result<()> {
    if !is_own && directory.join(OUT_MARKER).exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            prune(&path, written, false)?;
            if std::fs::read_dir(&path)?.next().is_none() {
                std::fs::remove_dir(&path)?;
            }
        } else if path.to_string_lossy().ends_with("_nml.rs")
            && !written.contains(&path)
            && std::fs::read_to_string(&path).is_ok_and(|text| text.starts_with(MARKER))
        {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Replace `path` with `content`, by a rename, unless it holds it already.
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|current| current == content) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("rs.navml-new");
    std::fs::write(&temporary, content)?;
    std::fs::rename(&temporary, path)
}
