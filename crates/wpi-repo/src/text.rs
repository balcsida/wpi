//! Comparing texts the way the C# code does, as far as that can be done
//! without the tables of the operating system.
//!
//! The C# compares platform IDs, firmware versions and paths with
//! `StringComparison.CurrentCultureIgnoreCase`, which asks the collation of
//! the user's language. That gives different answers on different PCs: on a
//! Hungarian system `ccs` equals `cscs`. The comparison here is the same on
//! every system: two texts are equal when they have the same characters,
//! where upper and lower case of one letter count as the same character.
//!
//! For ASCII text this differs from the C# only where the user's language has
//! rules for letter groups, like the Hungarian one above. Outside of ASCII it
//! also differs for texts that the collation takes as equal although their
//! characters differ: a letter with an accent against the letter followed by
//! a combining accent, characters that the collation ignores (soft hyphen,
//! zero width joiner) and ligatures.

use std::cmp::Ordering;

/// The upper case of one character, as .NET takes it for comparisons that
/// ignore case: the one-to-one mapping of Unicode. A character whose upper
/// case is more than one character (`ß`) stays as it is. So do the dotless
/// and dotted `i` of Turkish and the long `s`, which .NET leaves alone on
/// purpose although Unicode maps them to `I` and `S`.
fn upper(character: char) -> char {
    if matches!(character, '\u{0130}' | '\u{0131}' | '\u{017F}') {
        return character;
    }
    let mut mapped = character.to_uppercase();
    match (mapped.next(), mapped.next()) {
        (Some(single), None) => single,
        _ => character,
    }
}

/// One form for all cases of a character: the lower case of its upper case.
/// Going through the upper case brings the two forms of the Greek sigma
/// together, going back to lower case does the same for the Kelvin sign and K.
fn fold(character: char) -> char {
    let upper = upper(character);
    if matches!(upper, '\u{0130}' | '\u{0131}') {
        return upper;
    }
    let mut mapped = upper.to_lowercase();
    match (mapped.next(), mapped.next()) {
        (Some(single), None) => single,
        _ => upper,
    }
}

/// Whether two texts are the same apart from upper and lower case. Stands in
/// for `string.Equals(a, b, StringComparison.CurrentCultureIgnoreCase)`; see
/// the notes of this module for the difference.
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// [`eq_ignore_case`] for values that can be missing, which C# has as
/// `null`: two missing values are equal, a missing one equals nothing else.
pub(crate) fn eq_ignore_case_opt(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => eq_ignore_case(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// `text.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)`.
pub(crate) fn starts_with_ordinal_ignore_case(text: &str, prefix: &str) -> bool {
    let mut text = text.chars().map(upper);
    prefix
        .chars()
        .map(upper)
        .all(|expected| text.next() == Some(expected))
}

/// `string.Equals(a, b, StringComparison.OrdinalIgnoreCase)`.
pub(crate) fn eq_ordinal_ignore_case(a: &str, b: &str) -> bool {
    a.chars().map(upper).eq(b.chars().map(upper))
}

/// The order of `StringComparer.OrdinalIgnoreCase`: by the UTF-16 code units
/// of the upper case forms. Note that this puts `_` after all letters, which
/// an order by lower case would not.
pub(crate) fn cmp_ordinal_ignore_case(a: &str, b: &str) -> Ordering {
    let units = |text: &str| -> Vec<u16> {
        let upper: String = text.chars().map(upper).collect();
        upper.encode_utf16().collect()
    };
    units(a).cmp(&units(b))
}

/// `string.IsNullOrWhiteSpace`. Both .NET and Rust take the white space of
/// Unicode here. The documentation of .NET also lists U+001C to U+001F, but
/// the runtime does not count them.
pub(crate) fn is_null_or_white_space(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.chars().all(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_is_ignored_for_letters_of_any_script() {
        assert!(eq_ignore_case(
            "Nokia.MSM8974.P6180.2.2",
            "NOKIA.msm8974.p6180.2.2"
        ));
        assert!(eq_ignore_case("café", "CAFÉ"));
        assert!(eq_ignore_case("őű", "ŐŰ"));
        assert!(eq_ignore_case("σ", "ς"));
        assert!(eq_ignore_case("\u{212A}", "k"));
        assert!(eq_ignore_case("\u{10400}", "\u{10428}"));
        assert!(!eq_ignore_case("café", "cafe"));
        assert!(!eq_ignore_case("a", "a "));
        assert!(!eq_ignore_case("straße", "STRASSE"));
        assert!(!eq_ignore_case("i", "\u{0130}"));
        assert!(!eq_ignore_case("I", "\u{0131}"));
        assert!(!eq_ignore_case("s", "\u{017F}"));
        assert!(eq_ignore_case("", ""));
    }

    #[test]
    fn missing_values_only_equal_each_other() {
        assert!(eq_ignore_case_opt(None, None));
        assert!(!eq_ignore_case_opt(None, Some("")));
        assert!(!eq_ignore_case_opt(Some(""), None));
        assert!(eq_ignore_case_opt(Some("A"), Some("a")));
    }

    #[test]
    fn ordinal_prefix() {
        assert!(starts_with_ordinal_ignore_case(
            "Nokia.MSM8974.P6180.2.2",
            "NOKIA.msm8974.P6180"
        ));
        assert!(starts_with_ordinal_ignore_case("anything", ""));
        assert!(!starts_with_ordinal_ignore_case("Nokia", "Nokia.MSM"));
        assert!(!starts_with_ordinal_ignore_case("k", "\u{212A}"));
        assert!(starts_with_ordinal_ignore_case("CAFÉ.1.2", "café.1"));
    }

    #[test]
    fn ordinal_order_goes_by_upper_case() {
        let mut names = vec!["b", "a_", "Z", "a.b", "A-", "a b", "é", "B.a", "a\\x"];
        names.sort_by(|a, b| cmp_ordinal_ignore_case(a, b));
        assert_eq!(
            names,
            ["a b", "A-", "a.b", "a\\x", "a_", "b", "B.a", "Z", "é"]
        );
        assert!(eq_ordinal_ignore_case("X.EDE", "x.ede"));
        // What .NET keeps apart although Unicode has an upper case for them.
        assert!(!eq_ordinal_ignore_case("installs", "in\u{017F}talls"));
        assert!(!eq_ordinal_ignore_case("installs", "\u{0131}nstalls"));
    }

    #[test]
    fn white_space_as_dotnet_sees_it() {
        assert!(is_null_or_white_space(None));
        assert!(is_null_or_white_space(Some("")));
        assert!(is_null_or_white_space(Some(
            " \t\r\n\u{00A0}\u{2028}\u{0085}"
        )));
        assert!(!is_null_or_white_space(Some(" a ")));
        assert!(!is_null_or_white_space(Some("\u{001F}")));
        assert!(!is_null_or_white_space(Some("\u{200B}")));
    }
}
