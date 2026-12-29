//! Python's `fnmatch.fnmatchcase`, by hand: shell-style wildcards, case
//! counting.
//!
//! In navml because a file dialog lists through a wildcard and navml may not
//! import the file manager, which matches its masks with the same rule.

/// Whether `name` matches `pattern`: `*`, `?`, `[seq]` and `[!seq]` (with
/// ranges), anything else literal, and a `[` that never closes literal too.
pub fn fnmatch_case(name: &str, pattern: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    let pattern: Vec<char> = pattern.chars().collect();
    fnmatch(&name, &pattern)
}

/// [`fnmatch_case`] over characters.
fn fnmatch(name: &[char], pattern: &[char]) -> bool {
    match pattern.first() {
        None => name.is_empty(),
        Some('*') => (0..=name.len()).any(|skip| fnmatch(&name[skip..], &pattern[1..])),
        Some('?') => !name.is_empty() && fnmatch(&name[1..], &pattern[1..]),
        Some('[') => match bracket(pattern) {
            Some((set, negated, length)) => {
                let Some(&first) = name.first() else {
                    return false;
                };
                let inside = set.iter().any(|&(low, high)| low <= first && first <= high);
                inside != negated && fnmatch(&name[1..], &pattern[length..])
            }
            None => name.first() == Some(&'[') && fnmatch(&name[1..], &pattern[1..]),
        },
        Some(&literal) => name.first() == Some(&literal) && fnmatch(&name[1..], &pattern[1..]),
    }
}

/// A bracket expression's members, each an inclusive range.
type Ranges = Vec<(char, char)>;

/// The bracket expression at the head of `pattern`: its ranges, whether it
/// is negated, and how many characters it took -- `None` if it never
/// closes.  A `]` first in the set is a member, as `fnmatch` reads it.
fn bracket(pattern: &[char]) -> Option<(Ranges, bool, usize)> {
    let mut index = 1;
    let negated = pattern.get(index) == Some(&'!');
    if negated {
        index += 1;
    }
    let start = index;
    let mut set = Vec::new();
    loop {
        let &char = pattern.get(index)?;
        if char == ']' && index > start {
            return Some((set, negated, index + 1));
        }
        if pattern.get(index + 1) == Some(&'-')
            && let Some(&high) = pattern.get(index + 2)
            && high != ']'
        {
            set.push((char, high));
            index += 3;
        } else {
            set.push((char, char));
            index += 1;
        }
    }
}
