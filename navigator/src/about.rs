//! What the About box says, read from the project's own metadata.
//!
//! Python's `navigator/about.py`.  Nothing here is written twice: the name,
//! the summary, the licence, the author and the home page are the workspace
//! `Cargo.toml`'s `[workspace.package]` table, which Cargo hands every crate
//! that inherits it as `CARGO_PKG_*` at compile time.  Python has two places
//! to look -- `pyproject.toml` in a checkout, the distribution's `METADATA`
//! once installed, since a wheel carries no toml -- and prefers the file;
//! a compiled binary carries the table inside it, so there is one place,
//! and it is always the one the binary was built from.

/// The `[package]` facts the About box shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectInfo {
    pub version: String,
    pub summary: String,
    pub license: String,
    pub author: String,
    pub email: String,
    pub homepage: String,
}

/// The project's metadata, as this binary was built with it.
pub fn project_info() -> ProjectInfo {
    let (author, email) = split_author(
        env!("CARGO_PKG_AUTHORS")
            .split(':')
            .next()
            .unwrap_or_default(),
    );
    ProjectInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        summary: env!("CARGO_PKG_DESCRIPTION").to_string(),
        license: env!("CARGO_PKG_LICENSE").to_string(),
        author,
        email,
        homepage: env!("CARGO_PKG_HOMEPAGE").to_string(),
    }
}

/// `Name <address>` as its name and its address; either may be missing.
///
/// Cargo's spelling of an author, one string where `pyproject.toml` has a
/// table with `name` and `email` -- Python's `getaddresses` reads the same
/// form out of an installed copy's `Author-email`.
pub fn split_author(author: &str) -> (String, String) {
    let author = author.trim();
    match (author.find('<'), author.rfind('>')) {
        (Some(open), Some(close)) if open < close => (
            author[..open].trim().trim_matches('"').trim().to_string(),
            author[open + 1..close].trim().to_string(),
        ),
        _ if author.contains('@') && !author.contains(' ') => (String::new(), author.to_string()),
        _ => (author.to_string(), String::new()),
    }
}

/// The About box's text: DOS Navigator's `dlAbout` lines, with this project's
/// facts.
///
/// A fact the metadata does not carry is left out along with its line, and
/// the blank lines only ever separate groups that have something in them.
pub fn about_text(info: &ProjectInfo) -> String {
    let author = match (info.author.is_empty(), info.email.is_empty()) {
        (false, false) => format!("{} <{}>", info.author, info.email),
        (false, true) => info.author.clone(),
        _ => info.email.clone(),
    };
    let license = if info.license.is_empty() {
        String::new()
    } else {
        format!("License: {}", info.license)
    };
    let groups = [
        vec!["Navigator".to_string(), format!("Version {}", info.version)],
        vec![info.summary.clone()],
        vec![author, license],
        vec![info.homepage.clone()],
    ];
    groups
        .iter()
        .filter(|group| group.iter().any(|line| !line.is_empty()))
        .map(|group| {
            group
                .iter()
                .filter(|line| !line.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
