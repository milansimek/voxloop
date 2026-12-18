//! Deterministic whole-word speech filler removal for STT transcripts.

const EN_FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "erm", "er", "ah"];
const NL_FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "erm"];

fn filler_list_for_language(language: Option<&str>) -> Option<&'static [&'static str]> {
    match language.map(str::trim).filter(|s| !s.is_empty()) {
        None => Some(EN_FILLERS),
        Some(lang) => {
            let lower = lang.to_ascii_lowercase();
            if lower == "en" || lower.starts_with("en") {
                Some(EN_FILLERS)
            } else if lower == "nl" || lower.starts_with("nl") {
                Some(NL_FILLERS)
            } else {
                None
            }
        }
    }
}

fn is_word_boundary_blocker(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '\'' | '\u{2019}')
}

fn is_horizontal_space(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

fn is_lowercase_or_initial_cap(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase())
}

fn is_filler_word(word: &str, fillers: &[&str]) -> bool {
    if !is_lowercase_or_initial_cap(word) {
        return false;
    }
    let lower = word.to_ascii_lowercase();
    fillers.contains(&lower.as_str())
}

fn capitalize_first_char(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(s.len());
            for c in first.to_uppercase() {
                out.push(c);
            }
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

fn strip_line_fillers(line: &str, fillers: &[&str]) -> String {
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut pending_cap = false;

    while i < line.len() {
        let rest = &line[i..];
        let ch = rest.chars().next().unwrap();

        let prev_char = line[..i].chars().next_back();
        let preceded_by_blocker = prev_char.is_some_and(is_word_boundary_blocker);

        if ch.is_alphabetic() && !preceded_by_blocker {
            let word_len = rest
                .char_indices()
                .find(|&(_, c)| !c.is_alphabetic())
                .map(|(idx, _)| idx)
                .unwrap_or(rest.len());
            let word_end = i + word_len;
            let next_char = line[word_end..].chars().next();
            let followed_by_blocker = next_char.is_some_and(is_word_boundary_blocker);
            let word = &line[i..word_end];

            if !followed_by_blocker && is_filler_word(word, fillers) {
                if word.chars().next().is_some_and(|c| c.is_uppercase()) {
                    pending_cap = true;
                }

                let mut next_i = word_end;
                let after_word = &line[next_i..];
                if after_word.starts_with("...") {
                    next_i += 3;
                } else if after_word.starts_with('\u{2026}') {
                    next_i += '\u{2026}'.len_utf8();
                } else if after_word.starts_with(',') {
                    next_i += 1;
                }

                let after_punct = &line[next_i..];
                let trailing_ws_len = after_punct
                    .char_indices()
                    .find(|&(_, c)| !is_horizontal_space(c))
                    .map(|(idx, _)| idx)
                    .unwrap_or(after_punct.len());
                let after_ws = &after_punct[trailing_ws_len..];
                let next_non_ws = after_ws.chars().next();

                let ends_with_space = out.chars().next_back().is_some_and(is_horizontal_space);
                let at_end_or_closing_punct = next_non_ws.is_none()
                    || next_non_ws.is_some_and(|c| {
                        matches!(c, '.' | '?' | '!' | ',' | ';' | ':' | ')' | ']')
                    });

                if at_end_or_closing_punct {
                    while out.chars().next_back().is_some_and(is_horizontal_space) {
                        out.pop();
                    }
                    if out.ends_with(',')
                        && (next_non_ws.is_none()
                            || next_non_ws.is_some_and(|c| matches!(c, '.' | '?' | '!' | ';')))
                    {
                        out.pop();
                    }
                    next_i += trailing_ws_len;
                } else if out.is_empty() || ends_with_space {
                    next_i += trailing_ws_len;
                } else {
                    // Preceded by non-space punctuation like '(' or '"'; drop spaces after filler
                    next_i += trailing_ws_len;
                }

                i = next_i;
                continue;
            }

            if pending_cap {
                out.push_str(&capitalize_first_char(word));
                pending_cap = false;
            } else {
                out.push_str(word);
            }
            i = word_end;
            continue;
        }

        if matches!(ch, '.' | '?' | '!') {
            pending_cap = false;
        }
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Remove spoken filler words (such as "um", "uh", "erm") while preserving
/// words that merely contain those substrings, acronyms, hyphenated words,
/// newlines, and sentence-start capitalization.
pub fn strip_filler_words(text: &str, language: Option<&str>) -> String {
    let Some(fillers) = filler_list_for_language(language) else {
        return text.to_string();
    };
    if text.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            let segment = &text[start..idx];
            if let Some(cr_stripped) = segment.strip_suffix('\r') {
                out.push_str(&strip_line_fillers(cr_stripped, fillers));
                out.push_str("\r\n");
            } else {
                out.push_str(&strip_line_fillers(segment, fillers));
                out.push('\n');
            }
            start = idx + 1;
        }
    }
    if start <= text.len() {
        out.push_str(&strip_line_fillers(&text[start..], fillers));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::strip_filler_words;

    #[test]
    fn strips_english_fillers_and_hands_off_capitalization() {
        assert_eq!(
            strip_filler_words("Um, please send", None),
            "Please send"
        );
        assert_eq!(
            strip_filler_words("Um, please send", Some("en")),
            "Please send"
        );
        assert_eq!(
            strip_filler_words("Um, please send", Some("en-US")),
            "Please send"
        );
        assert_eq!(
            strip_filler_words("So, um, we should go.", Some("en")),
            "So, we should go."
        );
        assert_eq!(
            strip_filler_words("Um... uh, deploy now.", Some("en")),
            "Deploy now."
        );
        assert_eq!(
            strip_filler_words("Ah\u{2026} check the staging build.", Some("en")),
            "Check the staging build."
        );
        assert_eq!(
            strip_filler_words("Wait. Erm, what happened?", Some("en")),
            "Wait. What happened?"
        );
        assert_eq!(
            strip_filler_words("I think uhh we are ready, umm.", Some("en")),
            "I think we are ready."
        );
        assert_eq!(
            strip_filler_words("Well, er, that works.", Some("en")),
            "Well, that works."
        );
    }

    #[test]
    fn preserves_dutch_er_while_stripping_dutch_fillers() {
        assert_eq!(
            strip_filler_words("Er is uh een probleem", Some("nl")),
            "Er is een probleem"
        );
        assert_eq!(
            strip_filler_words("Um, er zijn erm twee opties.", Some("nl-NL")),
            "Er zijn twee opties."
        );
        assert_eq!(
            strip_filler_words("Ah, er staat iets klaar.", Some("nl")),
            "Ah, er staat iets klaar."
        );
    }

    #[test]
    fn leaves_other_languages_untouched() {
        let fr = "Um, er, c'est bon.";
        assert_eq!(strip_filler_words(fr, Some("fr")), fr);
        assert_eq!(strip_filler_words(fr, Some("de")), fr);
    }

    #[test]
    fn preserves_substrings_hyphens_apostrophes_and_acronyms() {
        let input = "We went to the ER and UM with an umbrella. Uh-huh, no error ahead!";
        assert_eq!(strip_filler_words(input, Some("en")), input);
        assert_eq!(
            strip_filler_words("Check um's status and non-er items.", Some("en")),
            "Check um's status and non-er items."
        );
    }

    #[test]
    fn preserves_newlines_and_handles_quotes_and_all_filler_lines() {
        assert_eq!(
            strip_filler_words("First line, um, ok.\nUm, second line.\r\nUh, third.", Some("en")),
            "First line, ok.\nSecond line.\r\nThird."
        );
        assert_eq!(
            strip_filler_words("\"Um, hello there\"", Some("en")),
            "\"Hello there\""
        );
        assert_eq!(strip_filler_words("Um, uh...", Some("en")), "");
    }
}
