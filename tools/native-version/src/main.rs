//! Map a Cargo (SemVer) version onto the Debian and RPM version strings.
//!
//! The port of Python's `packaging/linux/native_version.py`, which maps PEP
//! 440.  Cargo, Debian and RPM all order versions, and they do not agree on how
//! to *spell* a pre-release, so one has to be written differently in the
//! packages or it sorts on the wrong side of the final release.  Getting this
//! wrong is quiet: the package builds, installs, and then strands everybody
//! who took the pre-release, because `apt` sees no upgrade to offer them.
//!
//! SemVer marks a pre-release with `-`, which Debian would read as the start
//! of the revision and RPM refuses outright, being its own Version/Release
//! separator.  Debian's rule is that `~` sorts before everything, including
//! the end of the string, so the hyphen becomes a tilde:
//!
//! ```text
//! 1.0.0-alpha.1  ->  1.0.0~alpha.1
//! 1.0.0-rc.1     ->  1.0.0~rc.1
//! 1.0.0          ->  1.0.0
//! 1.0.0+build.5  ->  1.0.0+build.5
//! ```
//!
//! One tilde is enough here, where PEP 440 needed two for `.devN`.  Python
//! orders `dev` before `a`, against the alphabet; SemVer compares pre-release
//! identifiers as plain ASCII, so `dev` already sorts after `beta` in Cargo,
//! and dpkg past the tilde agrees.  Numeric identifiers compare as numbers in
//! both, and a shorter run of identifiers sorts first in both.  Build metadata
//! is not part of SemVer precedence at all; it is carried over as `+`, which
//! both package formats treat as an ordinary character that sorts after the
//! end of the string, as Python's local versions were.
//!
//! RPM has understood `~` the same way since 4.10, so one mapped string serves
//! both formats -- which is what lets a single nfpm config build the pair.

use std::process::ExitCode;

/// Whether `text` is a run of SemVer identifiers: dot-separated, each
/// non-empty and made of ASCII alphanumerics and hyphens.
fn are_identifiers(text: &str) -> bool {
    text.split('.').all(|identifier| {
        !identifier.is_empty()
            && identifier
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

/// Rewrite a SemVer version so Debian and RPM order it as Cargo does.
pub fn to_native(version: &str) -> Result<String, String> {
    let (version_part, build) = match version.split_once('+') {
        Some((head, build)) => (head, Some(build)),
        None => (version, None),
    };
    let (release, pre) = match version_part.split_once('-') {
        Some((release, pre)) => (release, Some(pre)),
        None => (version_part, None),
    };
    let numbers: Vec<&str> = release.split('.').collect();
    if numbers.len() != 3
        || numbers
            .iter()
            .any(|number| number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(format!("not a SemVer version: {version}"));
    }
    let mut out = release.to_string();
    if let Some(pre) = pre {
        if !are_identifiers(pre) {
            return Err(format!("not a SemVer pre-release: {version}"));
        }
        // A hyphen *inside* an identifier is legal SemVer and has no spelling
        // that both formats would order correctly and RPM would accept, so it
        // is refused rather than quietly mis-sorted.
        if pre.contains('-') {
            return Err(format!(
                "a hyphen inside a pre-release cannot be packaged: {version}"
            ));
        }
        out.push('~');
        out.push_str(pre);
    }
    if let Some(build) = build {
        if !are_identifiers(build) || build.contains('-') {
            return Err(format!("build metadata cannot be packaged: {version}"));
        }
        out.push('+');
        out.push_str(build);
    }
    Ok(out)
}

const USAGE: &str = "usage: native-version [-h] version";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.as_slice() {
        [flag] if flag == "-h" || flag == "--help" => {
            println!(
                "{USAGE}\n\nMap a Cargo (SemVer) version onto the Debian and RPM version strings.\n\n\
                 positional arguments:\n  version     a SemVer version, e.g. 1.0.0-rc.1"
            );
            ExitCode::SUCCESS
        }
        [version] => match to_native(version) {
            Ok(native) => {
                println!("{native}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("{USAGE}\nnative-version: error: {message}");
                ExitCode::from(2)
            }
        },
        _ => {
            eprintln!("{USAGE}\nnative-version: error: expected one version");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests;
