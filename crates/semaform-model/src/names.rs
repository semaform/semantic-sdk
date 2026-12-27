//! Compares names. SQL identifier rules are not applied here.
//!
//! Both comparisons use full Unicode case folding, as upstream's validator does, and
//! neither normalizes the text.

use icu_casemap::CaseMapper;

/// Declarations with equal keys collide. One pair of surrounding double quotes is
/// dropped, so `id` collides with `"ID"`. SQL tells those apart, but a model that
/// declares both cannot be deployed everywhere.
pub(crate) fn collision_key(name: &str) -> String {
    match unquoted(name) {
        Some(inner) => reference_key(&inner),
        None => reference_key(name),
    }
}

/// A reference finds a declaration with an equal key. Quotes are part of the name.
pub(crate) fn reference_key(name: &str) -> String {
    CaseMapper::new().fold_string(name).into_owned()
}

/// The name inside well-formed quotes.
fn unquoted(name: &str) -> Option<String> {
    let inner = name.strip_prefix('"')?.strip_suffix('"')?;
    let unpaired = inner.replace("\"\"", "").contains('"');
    (!inner.is_empty() && !unpaired).then(|| inner.replace("\"\"", "\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declarations_collide_across_case_and_quotes() {
        for (a, b) in [
            ("id", "ID"),
            ("id", "\"id\""),
            ("id", "\"ID\""),
            ("straße", "STRASSE"),
            ("ΣΑΣ", "σας"),
        ] {
            assert_eq!(collision_key(a), collision_key(b), "{a} {b}");
        }
        assert_eq!(collision_key("\"a\"\"b\""), "a\"b");
        for literal in ["\"id", "id\"", "\"\"", "\"", "\"a\"b\"", "\"a\"\""] {
            assert_eq!(collision_key(literal), literal);
        }
        // No Unicode normalization.
        assert_ne!(collision_key("\u{e9}"), collision_key("e\u{301}"));
    }

    #[test]
    fn references_ignore_case_but_not_quotes() {
        assert_eq!(reference_key("STRASSE"), reference_key("straße"));
        assert_ne!(reference_key("\"ID\""), reference_key("id"));
        assert_eq!(reference_key("\"ID\""), reference_key("\"id\""));
    }
}
