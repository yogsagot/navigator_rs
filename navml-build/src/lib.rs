//! navml's toolchain: the `.nml` parser and the code generator, run from a
//! `build.rs`.
//!
//! Python's `navml/parser.py` and the seven generator modules behind
//! `python -m navml build`.  Python checks its generated files into the
//! repository and regenerates them on request; Rust generates them at every
//! build, into `OUT_DIR`, so a generated half can never drift from its markup
//! and there is no `--check` to run.  That is why this is a crate of its own:
//! a build script cannot depend on the crate it builds, so the toolchain
//! cannot live in `navml`, which re-exports the parser for whoever wants to
//! read a document at run time.
//!
//! The modules form a one-way chain, as Python's do:
//!
//! * [`parser`] reads a document and resolves nothing;
//! * [`expression`] rewrites the free names of one expression;
//! * [`source`] reads a hand-written `.rs` without compiling it;
//! * [`resolve`] follows a document's `use` lines to the components they
//!   name, and is the only module that reads files a document did not;
//! * [`checks`] refuses everything those components reveal;
//! * [`generator`] writes the Rust;
//! * [`model`] checks and writes a document that declares a table, which
//!   needs none of the three before it;
//! * [`build`] orders a directory of documents and writes each one out.
//!
//! **The generator cannot look a type up**: Python's imports the classes a
//! document names and asks them what they declare and emit, and a build
//! script has nothing to import.  So it reads instead -- an imported
//! component's own `.nml`, its hand-written `.rs` by [`source`], and navkit's
//! [`navkit::widget::GEOMETRY_FIELDS`] for what every widget has -- and what
//! no file says, rustc checks at the generated line, which cites the markup.

pub mod build;
pub mod checks;
pub mod errors;
pub mod expression;
pub mod generator;
mod lexer;
pub mod model;
pub mod parser;
pub mod resolve;
pub mod source;

pub use errors::MarkupError;
