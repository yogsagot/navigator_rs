//! What a quick search matches: the one rule a file panel and a tree share.
//!
//! Midnight Commander's: what has been typed is the start of a name, case
//! folded, with `*` and `?` as wildcards and everything else literal.
//! Python's `navml/quick_search.py` compiles a regular expression; no allowed
//! crate has one, and a prefix with two wildcards is a few lines by hand.

/// Whether `name` begins with `text`: case folded, `*` standing for any run
/// of characters and `?` for any one -- Python's `name_pattern(text).match`.
pub fn begins_with(name: &str, text: &str) -> bool {
    let name: Vec<char> = name.to_lowercase().chars().collect();
    let pattern: Vec<char> = text.to_lowercase().chars().collect();
    matches(&name, &pattern)
}

fn matches(name: &[char], pattern: &[char]) -> bool {
    match pattern.first() {
        None => true,
        Some('*') => (0..=name.len()).any(|skip| matches(&name[skip..], &pattern[1..])),
        Some('?') => !name.is_empty() && matches(&name[1..], &pattern[1..]),
        Some(&literal) => name.first() == Some(&literal) && matches(&name[1..], &pattern[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::begins_with;

    #[test]
    fn a_prefix_case_folded_with_two_wildcards() {
        assert!(begins_with("Readme.md", "read"));
        assert!(begins_with("readme.md", "READ"));
        assert!(!begins_with("readme.md", "eadme"));
        assert!(begins_with("readme.md", "*me"));
        assert!(begins_with("readme.md", "r?ad"));
        assert!(!begins_with("r", "r?"));
        assert!(begins_with("anything", ""));
        // Everything else is literal: a dot is a dot.
        assert!(!begins_with("readme", "read."));
    }
}
