//! The SemVer -> Debian/RPM version mapping.
//!
//! Tested against `dpkg` itself rather than only against a table of expected
//! strings, because the property that matters is not what the mapping writes
//! but whether the package manager *orders* the result the way Cargo does.  A
//! mapping that looks right and sorts wrong is the failure mode -- it builds,
//! installs, and then silently offers no upgrade to whoever took the
//! pre-release.

use std::process::Command;

use super::to_native;

/// SemVer's own ordering, weakest first -- the example from the SemVer
/// specification, with `dev` and a two-digit number added where PEP 440 and
/// the alphabet would disagree.  Everything below asserts that the mapping
/// preserves it.
const ASCENDING: [&str; 11] = [
    "1.0.0-alpha",
    "1.0.0-alpha.1",
    "1.0.0-alpha.2",
    "1.0.0-alpha.10",
    "1.0.0-alpha.beta",
    "1.0.0-beta",
    "1.0.0-beta.2",
    "1.0.0-dev.5",
    "1.0.0-rc.1",
    "1.0.0",
    "1.0.1",
];

/// `dpkg --compare-versions`, or `None` where there is no dpkg to ask.
fn compare(left: &str, operator: &str, right: &str) -> Option<bool> {
    let status = Command::new("dpkg")
        .args(["--compare-versions", left, operator, right])
        .status()
        .ok()?;
    Some(status.success())
}

fn native(version: &str) -> String {
    to_native(version).unwrap()
}

#[test]
fn the_mapping() {
    let cases = [
        ("0.0.1", "0.0.1"),
        ("1.0.0", "1.0.0"),
        ("1.0.0-alpha.1", "1.0.0~alpha.1"),
        ("1.0.0-rc.1", "1.0.0~rc.1"),
        ("1.0.0-dev.5", "1.0.0~dev.5"),
        ("1.0.0+g57ccd03", "1.0.0+g57ccd03"),
        ("1.0.0-rc.1+g57ccd03", "1.0.0~rc.1+g57ccd03"),
    ];
    for (version, expected) in cases {
        assert_eq!(native(version), expected, "{version}");
    }
}

/// RPM reads `-` as its Version/Release separator, so it cannot occur.
#[test]
fn no_hyphen_ever_appears() {
    assert!(
        ASCENDING
            .iter()
            .all(|version| !native(version).contains('-'))
    );
}

#[test]
fn the_mapping_preserves_semver_order() {
    for pair in ASCENDING.windows(2) {
        let (lower, higher) = (native(pair[0]), native(pair[1]));
        let Some(is_lower) = compare(&format!("{lower}-1"), "lt", &format!("{higher}-1")) else {
            eprintln!("skipped: dpkg is what does the comparing");
            return;
        };
        assert!(
            is_lower,
            "{} -> {lower} does not sort below {} -> {higher}",
            pair[0], pair[1]
        );
    }
}

/// Why `dev` needs no second tilde here, where PEP 440's `.devN` did.
///
/// Python orders `.dev5` before `a1`, which a single tilde inverts.  SemVer
/// already orders `dev` after `beta` -- ASCII, as dpkg compares past the
/// tilde -- so the one tilde keeps the order Cargo itself has.
#[test]
fn a_single_tilde_keeps_dev_where_semver_puts_it() {
    let Some(is_after) = compare(&native("1.0.0-dev.5"), "gt", &native("1.0.0-beta.2")) else {
        eprintln!("skipped: dpkg is what does the comparing");
        return;
    };
    assert!(is_after);
}

/// The one that strands users if it is wrong.
#[test]
fn a_prerelease_sorts_below_its_release() {
    for pre in ["1.0.0-alpha", "1.0.0-dev.5", "1.0.0-rc.1"] {
        let Some(is_lower) = compare(&format!("{}-1", native(pre)), "lt", "1.0.0-1") else {
            eprintln!("skipped: dpkg is what does the comparing");
            return;
        };
        assert!(is_lower, "{pre}");
    }
}

/// Silently mangling it would make the package sort somewhere else.
#[test]
fn a_hyphen_inside_a_prerelease_is_refused_rather_than_mangled() {
    assert!(to_native("1.0.0-x-y").is_err());
}

#[test]
fn what_is_not_semver_is_refused() {
    for version in [
        "1.0",
        "1.0.0.0",
        "v1.0.0",
        "1.0.0-",
        "1.0.0-a..b",
        "1!2.0.0",
    ] {
        assert!(to_native(version).is_err(), "{version}");
    }
}
