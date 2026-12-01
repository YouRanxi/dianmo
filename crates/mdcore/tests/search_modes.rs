use mdcore::search::{self, Options};

#[test]
fn literal_replace_must_not_expand_dollar_groups() {
    let (out, n) = search::replace_all("price: 5", "5", "$1", &Options::default()).unwrap();
    assert_eq!(n, 1);
    // literal mode: the replacement is text, so `$1` must survive verbatim
    assert_eq!(out, "price: $1", "literal replacement must keep the dollar sign");
}

#[test]
fn regex_replace_expands_groups() {
    let o = Options { case_sensitive: true, whole_word: false, regex: true };
    let (out, n) = search::replace_all("a1 b2", r"([a-z])(\d)", "$2$1", &o).unwrap();
    assert_eq!(n, 2);
    assert_eq!(out, "1a 2b");
}

#[test]
fn whole_word_is_honoured_in_regex_mode() {
    let o = Options { case_sensitive: true, whole_word: true, regex: true };
    let hits = search::search("cat category", "cat", &o, 100).unwrap();
    assert_eq!(hits.len(), 1, "whole-word should not match inside `category`");
}

#[test]
fn replace_is_case_insensitive_but_keeps_replacement_text() {
    let o = Options::default();
    let (out, n) = search::replace_all("Alpha alpha", "ALPHA", "x", &o).unwrap();
    assert_eq!(n, 2);
    assert_eq!(out, "x x");
}
