//! Forms used by the local file keyword index. Source text is kept verbatim.

/// The plain letters of a Hebrew character: final forms folded, and the
/// presentation forms (U+FB1D to U+FB4F) some PDFs hold taken apart.
fn base_letters(c: char) -> Option<&'static str> {
    Some(match c {
        'א' | '\u{fb21}' | '\u{fb2e}' | '\u{fb2f}' | '\u{fb30}' => "א",
        'ב' | '\u{fb31}' | '\u{fb4c}' => "ב",
        'ג' | '\u{fb32}' => "ג",
        'ד' | '\u{fb22}' | '\u{fb33}' => "ד",
        'ה' | '\u{fb23}' | '\u{fb34}' => "ה",
        'ו' | '\u{fb35}' | '\u{fb4b}' => "ו",
        'ז' | '\u{fb36}' => "ז",
        'ח' => "ח",
        'ט' | '\u{fb38}' => "ט",
        'י' | '\u{fb1d}' | '\u{fb39}' => "י",
        'כ' | 'ך' | '\u{fb24}' | '\u{fb3a}' | '\u{fb3b}' | '\u{fb4d}' => "כ",
        'ל' | '\u{fb25}' | '\u{fb3c}' => "ל",
        'מ' | 'ם' | '\u{fb26}' | '\u{fb3e}' => "מ",
        'נ' | 'ן' | '\u{fb40}' => "נ",
        'ס' | '\u{fb41}' => "ס",
        'ע' | '\u{fb20}' => "ע",
        'פ' | 'ף' | '\u{fb43}' | '\u{fb44}' | '\u{fb4e}' => "פ",
        'צ' | 'ץ' | '\u{fb46}' => "צ",
        'ק' | '\u{fb47}' => "ק",
        'ר' | '\u{fb27}' | '\u{fb48}' => "ר",
        'ש' | '\u{fb2a}' | '\u{fb2b}' | '\u{fb2c}' | '\u{fb2d}' | '\u{fb49}' => "ש",
        'ת' | '\u{fb28}' | '\u{fb4a}' => "ת",
        // The Yiddish digraphs: U+FB1F is U+05F2 with a point.
        '\u{5f0}' => "וו",
        '\u{5f1}' => "וי",
        '\u{5f2}' | '\u{fb1f}' => "יי",
        '\u{fb4f}' => "אל",
        _ => return None,
    })
}

pub(crate) fn is_letter(c: char) -> bool {
    base_letters(c).is_some()
}

fn is_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0591}'..='\u{05bd}' | '\u{05bf}' | '\u{05c1}'..='\u{05c2}'
            | '\u{05c4}'..='\u{05c5}' | '\u{05c7}' | '\u{fb1e}' | '׳' | '״' | '\'' | '"'
    )
}

/// Word processors type these for geresh and gershayim, and also around words.
fn is_typographic_quote(c: char) -> bool {
    matches!(c, '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}' | '\u{201e}')
}

/// Whether the character at `at` stands between two Hebrew letters. Only there
/// is a typographic quote part of the word, so don’t and ”word” split as before.
fn inside_hebrew_word(text: &str, at: usize, c: char) -> bool {
    text[at + c.len_utf8()..].starts_with(is_letter)
        && text[..at].trim_end_matches(is_mark).ends_with(is_letter)
}

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    text.char_indices()
        .filter(|&(at, c)| {
            !c.is_alphanumeric()
                && !is_mark(c)
                && !(is_typographic_quote(c) && inside_hebrew_word(text, at, c))
        })
        .map(|(at, c)| (at, at + c.len_utf8()))
        .chain(std::iter::once((text.len(), text.len())))
        .map(move |(end, next)| &text[std::mem::replace(&mut start, next)..end])
        .filter(|word| !word.is_empty())
}

fn normalize_token(word: &str) -> Option<String> {
    let in_word = |c| is_letter(c) || is_mark(c) || is_typographic_quote(c);
    if !word.chars().any(is_letter) || !word.chars().all(in_word) {
        return None;
    }
    Some(word.chars().filter_map(base_letters).collect())
}

fn strip_prefixes(word: &str) -> impl Iterator<Item = &str> {
    // Keep both intermediate forms and protect מלון from becoming לון,
    // including after a genuine prefix has already been removed.
    std::iter::successors(Some(word), |rest| {
        let rest = *rest;
        let first = rest.chars().next()?;
        let tail = &rest[first.len_utf8()..];
        ("והבכלמש".contains(first) && tail.chars().count() >= 3 && rest != "מלונ")
            .then_some(tail)
    })
    .skip(1)
    .take(2)
}

/// Tag original normalized words separately from expansions so FTS can
/// distinguish literal matches from words found only by dropping a prefix.
pub(crate) fn index_terms(text: &str) -> String {
    tagged_terms(tokens(text).filter_map(normalize_token))
}

fn tagged_terms(words: impl Iterator<Item = String>) -> String {
    let mut out = String::new();
    for word in words {
        out.push('w');
        out.push_str(&word);
        out.push(' ');
        for base in strip_prefixes(&word) {
            out.push('p');
            out.push_str(base);
            out.push(' ');
        }
    }
    out
}

/// The terms an index of version 1 holds: it split at typographic quotes and
/// skipped presentation forms. Only for the refresh of such an index, which
/// must name the stored terms to remove them. Never change what it returns.
fn index_terms_v1(text: &str) -> String {
    let is_letter = |c: char| ('א'..='ת').contains(&c);
    let is_mark = |c: char| is_mark(c) && c != '\u{fb1e}';
    tagged_terms(
        text.split(|c: char| !c.is_alphanumeric() && !is_mark(c))
            .filter(|word| word.chars().any(is_letter) && word.chars().all(|c| is_letter(c) || is_mark(c)))
            .map(|word| word.chars().filter(|&c| is_letter(c)).filter_map(base_letters).collect()),
    )
}

/// The version 1 and the current terms of a text, if they differ.
pub(crate) fn terms_changed_since_v1(text: &str) -> Option<(String, String)> {
    let (old, new) = (index_terms_v1(text), index_terms(text));
    (old != new).then_some((old, new))
}

/// Whether the terms of a UTF-8 text can differ from version 1 at all: it holds
/// U+05F0 to U+05F2, U+FB1D to U+FB4F, or a typographic quote that may stand
/// between Hebrew letters. Works on bytes, as it reads every indexed text, and
/// skips the quotes of don’t and “שלום”, which are too common to look closer.
pub(crate) fn may_differ_from_v1(text: &[u8]) -> bool {
    text.iter().enumerate().any(|(at, byte)| match byte {
        0xd7 => matches!(text.get(at + 1), Some(0xb0..=0xb2)),
        0xef => matches!(text.get(at + 1..at + 3), Some([0xac, 0x9d..=0xbf] | [0xad, ..=0x8f])),
        // A form from the block above right after the quote is found by itself.
        0xe2 => {
            matches!(text.get(at + 1..at + 4), Some([0x80, 0x98 | 0x99 | 0x9c..=0x9e, 0xd7]))
                && text[..at].last().is_some_and(|&b| !b.is_ascii() || b == b'\'' || b == b'"')
        }
        _ => false,
    })
}

/// The expanded MATCH query and its exact-match subset. Scope raw terms to
/// the original columns so synthetic terms never satisfy a Latin query.
pub(crate) fn file_queries(input: &str) -> (String, Option<String>) {
    const RAW: &str = "{name path content}";
    if !input.chars().any(is_letter) {
        let raw = crate::db::build_fts_query(input);
        return if raw.is_empty() {
            (raw, None)
        } else {
            (format!("{RAW}:({raw})"), None)
        };
    }

    let mut expanded = Vec::new();
    let mut exact = Vec::new();
    for chunk in input.split_whitespace() {
        // Preserve the existing query behavior for non-Hebrew chunks.
        let words: Vec<_> = if chunk.chars().any(is_letter) {
            tokens(chunk).collect()
        } else {
            vec![chunk]
        };
        for word in words {
            // Punctuation alone has no FTS term and would empty the AND.
            if !word.chars().any(char::is_alphanumeric) {
                continue;
            }
            let raw = crate::db::build_fts_query(word);
            let raw = format!("{RAW}:({raw})");
            let Some(norm) = normalize_token(word) else {
                exact.push(raw.clone());
                expanded.push(raw);
                continue;
            };
            exact.push(format!("he_terms:w{norm}"));
            let mut forms = vec![raw, format!("he_terms:w{norm}"), format!("he_terms:p{norm}")];
            // Query-side stripping matches a full original word. Do not
            // join two words solely because both have a stripped variant.
            forms.extend(strip_prefixes(&norm).map(|base| format!("he_terms:w{base}")));
            expanded.push(format!("({})", forms.join(" OR ")));
        }
    }
    (expanded.join(" AND "), Some(exact.join(" AND ")))
}

/// The FTS content column cannot highlight hits satisfied by synthetic
/// Hebrew terms. Match those terms back to verbatim words in the content.
pub(crate) fn expanded_snippet(text: &str, query: &str) -> Option<String> {
    let words: Vec<_> = tokens(query).filter_map(normalize_token).collect();
    if words.is_empty() {
        return None;
    }
    let ascii: Vec<_> = tokens(query)
        .filter(|word| word.bytes().all(|c| c.is_ascii_alphanumeric()))
        .map(str::to_ascii_lowercase)
        .collect();
    let matches_hebrew = |word: &str| normalize_token(word).is_some_and(|norm| {
        words.iter().any(|query| {
            norm == *query
                || strip_prefixes(&norm).any(|base| base == query)
                || strip_prefixes(query).any(|base| base == norm)
        })
    });
    let offset = |word: &str| word.as_ptr() as usize - text.as_ptr() as usize;
    let anchor = tokens(text).find(|word| matches_hebrew(word))?;
    let at = offset(anchor);
    let start = text[..at].char_indices().rev().nth(24).map_or(0, |(i, _)| i);
    let end = text[at + anchor.len()..].char_indices().nth(80)
        .map_or(text.len(), |(i, _)| at + anchor.len() + i);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let mut cursor = start;
    for word in tokens(&text[start..end]).filter(|word| {
        matches_hebrew(word)
            || (word.is_ascii() && ascii.iter().any(|query| word.to_ascii_lowercase().starts_with(query)))
    }) {
        let from = offset(word);
        out.push_str(&text[cursor..from]);
        out.push('\u{1}');
        out.push_str(word);
        out.push('\u{2}');
        cursor = from + word.len();
    }
    out.push_str(&text[cursor..end]);
    if end < text.len() {
        out.push('…');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_keep_short_words_and_protect_known_collisions() {
        assert_eq!(
            index_terms("הַבַּיִת־צה״ל מלון המלון מים"),
            "wהבית pבית wצהל wמלונ wהמלונ pמלונ wמימ "
        );
        assert_eq!(index_terms("ובבית"), "wובבית pבבית pבית ");
        assert_eq!(index_terms("קובץ42 report"), "");
    }
    #[test]
    fn typographic_quotes_join_only_hebrew_letters() {
        for (text, terms) in [
            ("צה”ל", "wצהל "),
            ("צה“ל", "wצהל "),
            ("צה„ל", "wצהל "),
            ("ג’ירפה", "wגירפה "),
            ("ג‘ירפה", "wגירפה "),
            ("צַהַ”ל", "wצהל "),
            ("”שלום”", "wשלומ pלומ "),
            ("„שלום“ ‘שלום’", "wשלומ pלומ wשלומ pלומ "),
            ("“בית ספר”", "wבית wספר "),
            ("רח’ שלום”, “בית”", "wרח wשלומ pלומ wבית "),
            ("שלום”world", "wשלומ pלומ "),
            ("don’t “quoted” ‘it’", ""),
        ] {
            assert_eq!(index_terms(text), terms, "{text}");
        }
        let words = |text| tokens(text).collect::<Vec<_>>();
        assert_eq!(words("don’t “quoted” rock’n’roll"), ["don", "t", "quoted", "rock", "n", "roll"]);
        assert_eq!(words("’”"), [""; 0]);
    }

    #[test]
    fn presentation_forms_index_as_their_base_letters() {
        // NFKD of every assigned letter in the block, points removed.
        for (form, plain) in [
            ('\u{fb1d}', "י"), ('\u{fb1f}', "יי"), ('\u{fb20}', "ע"), ('\u{fb21}', "א"), ('\u{fb22}', "ד"),
            ('\u{fb23}', "ה"), ('\u{fb24}', "כ"), ('\u{fb25}', "ל"), ('\u{fb26}', "ם"), ('\u{fb27}', "ר"),
            ('\u{fb28}', "ת"), ('\u{fb2a}', "ש"), ('\u{fb2b}', "ש"), ('\u{fb2c}', "ש"), ('\u{fb2d}', "ש"),
            ('\u{fb2e}', "א"), ('\u{fb2f}', "א"), ('\u{fb30}', "א"), ('\u{fb31}', "ב"), ('\u{fb32}', "ג"),
            ('\u{fb33}', "ד"), ('\u{fb34}', "ה"), ('\u{fb35}', "ו"), ('\u{fb36}', "ז"), ('\u{fb38}', "ט"),
            ('\u{fb39}', "י"), ('\u{fb3a}', "ך"), ('\u{fb3b}', "כ"), ('\u{fb3c}', "ל"), ('\u{fb3e}', "מ"),
            ('\u{fb40}', "נ"), ('\u{fb41}', "ס"), ('\u{fb43}', "ף"), ('\u{fb44}', "פ"), ('\u{fb46}', "צ"),
            ('\u{fb47}', "ק"), ('\u{fb48}', "ר"), ('\u{fb49}', "ש"), ('\u{fb4a}', "ת"), ('\u{fb4b}', "ו"),
            ('\u{fb4c}', "ב"), ('\u{fb4d}', "כ"), ('\u{fb4e}', "פ"), ('\u{fb4f}', "אל"),
        ] {
            assert_eq!(index_terms(&form.to_string()), index_terms(plain), "{form:?}");
        }
        assert_eq!(index_terms("\u{fb2a}לום"), "wשלומ pלומ ");
        assert_eq!(index_terms("\u{fb4f}והים"), "wאלוהימ ");
        assert_eq!(index_terms("ב\u{fb1e}ית"), "wבית ", "a mark");
        assert_eq!(index_terms("בית\u{fb29}ספר"), "wבית wספר ", "a plus sign");
    }

    #[test]
    fn version_one_terms_stay_as_they_were_stored() {
        for (text, terms) in [
            ("הַבַּיִת־צה״ל מלון המלון מים", "wהבית pבית wצהל wמלונ wהמלונ pמלונ wמימ "),
            ("ץףןםך ובבית קובץ42", "wצפנמכ wובבית pבבית pבית "),
            ("חיילי צה”ל", "wחיילי wצה wל "),
            ("\u{fb2a}לום רב \u{5f0}", "wרב "),
        ] {
            assert_eq!(index_terms_v1(text), terms, "{text}");
        }
    }

    /// Every text of up to five of these characters: a miss would leave stale
    /// terms in the index, and the next change of that row would corrupt it.
    #[test]
    fn the_byte_test_finds_every_text_whose_terms_changed() {
        const CHARS: [&str; 13] =
            ["א", "ם", "\u{5b7}", "״", "'", " ", "a", "‘", "”", "\u{2013}", "\u{5f0}", "\u{fb1e}", "\u{fb4f}"];
        let mut changed = 0;
        for mut n in 0..CHARS.len().pow(5) {
            let mut text = String::new();
            while n > 0 {
                text.push_str(CHARS[n % CHARS.len()]);
                n /= CHARS.len();
            }
            if terms_changed_since_v1(&text).is_some() {
                changed += 1;
                assert!(may_differ_from_v1(text.as_bytes()), "{text:?}");
            }
        }
        assert!(changed > 0);
        for c in ('\u{5f0}'..='\u{5f2}').chain('\u{fb1d}'..='\u{fb4f}') {
            assert!(may_differ_from_v1(c.to_string().as_bytes()), "{c:?}");
        }
        for quote in ['\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{201e}'] {
            assert!(may_differ_from_v1(format!("צה{quote}ל").as_bytes()), "{quote}");
        }
        assert!(!may_differ_from_v1("don’t “שלום” \u{2013} 'בית' ״ספר״ \u{fb01}".as_bytes()));
    }
}
