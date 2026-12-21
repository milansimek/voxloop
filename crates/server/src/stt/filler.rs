//! Deterministic speech filler, stutter, and discourse-tic cleaner for STT transcripts.

const EN_FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "erm", "er", "ah"];
const NL_FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "erm"];

const PRESERVED_DOUBLE_WORDS: &[&str] = &[
    "had", "that", "no", "yes", "yeah", "ha", "bye", "blah", "my", "very", "really", "many",
    "much", "way", "far", "long", "okay", "ok", "well", "now", "there", "hey", "oh", "hear",
    "wait", "stop", "ja", "nee", "heel",
];

const YOU_KNOW_KEEP_BEFORE: &[&str] = &[
    "do",
    "did",
    "don't",
    "doesn't",
    "didn't",
    "if",
    "as",
    "what",
    "how",
    "whether",
    "when",
    "where",
    "why",
    "who",
    "which",
    "let",
    "would",
    "should",
    "could",
    "will",
    "can",
    "may",
    "might",
    "must",
    "think",
    "thought",
    "believe",
    "hope",
    "wish",
    "guess",
    "suppose",
    "assume",
    "know",
    "since",
    "because",
    "until",
    "unless",
    "before",
    "after",
    "once",
    "that",
    "only",
    "all",
    "everything",
    "anything",
    "nothing",
    "something",
    "anyone",
    "everyone",
    "nobody",
    "someone",
    "make",
    "sure",
];

const YOU_KNOW_START_KEEP_AFTER: &[&str] = &[
    "my",
    "your",
    "our",
    "their",
    "his",
    "her",
    "its",
    "the",
    "a",
    "an",
    "this",
    "that",
    "these",
    "those",
    "him",
    "them",
    "me",
    "us",
    "it",
    "how",
    "why",
    "where",
    "when",
    "who",
    "whom",
    "whose",
    "which",
    "what",
    "if",
    "whether",
    "about",
    "all",
    "everything",
    "anything",
    "nothing",
    "something",
    "anyone",
    "everyone",
    "nobody",
    "someone",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FillerLanguage {
    English,
    Dutch,
}

impl FillerLanguage {
    fn fillers(self) -> &'static [&'static str] {
        match self {
            Self::English => EN_FILLERS,
            Self::Dutch => NL_FILLERS,
        }
    }
}

fn language_mode(language: Option<&str>) -> Option<FillerLanguage> {
    match language.map(str::trim).filter(|s| !s.is_empty()) {
        None => Some(FillerLanguage::English),
        Some(lang) => {
            let lower = lang.to_ascii_lowercase();
            if lower == "en" || lower.starts_with("en") {
                Some(FillerLanguage::English)
            } else if lower == "nl" || lower.starts_with("nl") {
                Some(FillerLanguage::Dutch)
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

fn is_space_only_sep(sep: &str) -> bool {
    !sep.is_empty() && sep.chars().all(is_horizontal_space)
}

fn is_comma_or_space_sep(sep: &str) -> bool {
    if sep.is_empty() {
        return false;
    }
    let mut commas = 0usize;
    for c in sep.chars() {
        if c == ',' {
            commas += 1;
            if commas > 1 {
                return false;
            }
        } else if !is_horizontal_space(c) {
            return false;
        }
    }
    true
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

#[derive(Clone, Copy, Debug)]
struct Token {
    start: usize,
    end: usize,
}

fn tokenize_line(line: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < line.len() {
        let ch = line[i..].chars().next().unwrap();
        if ch.is_alphanumeric() {
            let start = i;
            let mut j = i + ch.len_utf8();
            let mut end = j;

            while j < line.len() {
                let c = line[j..].chars().next().unwrap();
                if c.is_alphanumeric() {
                    j += c.len_utf8();
                    end = j;
                } else if matches!(c, '_' | '-' | '\'' | '\u{2019}') {
                    let after_joiner = j + c.len_utf8();
                    if line[after_joiner..]
                        .chars()
                        .next()
                        .is_some_and(char::is_alphanumeric)
                    {
                        j = after_joiner;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }

            tokens.push(Token { start, end });
            i = end;
        } else {
            i += ch.len_utf8();
        }
    }

    tokens
}

fn contains_digit(word: &str) -> bool {
    word.chars().any(|c| c.is_ascii_digit())
}

fn is_all_caps_acronym(word: &str) -> bool {
    let mut alpha_count = 0usize;
    for c in word.chars() {
        if c.is_alphabetic() {
            if !c.is_uppercase() {
                return false;
            }
            alpha_count += 1;
        }
    }
    alpha_count >= 2
}

fn can_collapse_phrase(line: &str, tokens: &[Token], lowered: &[String], start: usize, len: usize) -> bool {
    if len == 1 {
        let word = &line[tokens[start].start..tokens[start].end];
        if contains_digit(word) || is_all_caps_acronym(word) {
            return false;
        }
        return !PRESERVED_DOUBLE_WORDS.contains(&lowered[start].as_str());
    }

    // Never collapse phrases made exclusively of numbers or ALL-CAPS acronyms (e.g. "1 2 1 2").
    let all_numeric_or_acronym = (0..len).all(|offset| {
        let word = &line[tokens[start + offset].start..tokens[start + offset].end];
        contains_digit(word) || is_all_caps_acronym(word)
    });
    if all_numeric_or_acronym {
        return false;
    }

    // Never collapse repeated preserved words like "ha ha ha ha" or "blah blah blah blah".
    let first = &lowered[start];
    if PRESERVED_DOUBLE_WORDS.contains(&first.as_str())
        && (1..len).all(|offset| &lowered[start + offset] == first)
    {
        return false;
    }

    true
}

fn collapse_stutters_once(line: &str) -> (String, bool) {
    let tokens = tokenize_line(line);
    if tokens.len() < 2 {
        return (line.to_string(), false);
    }

    let lowered: Vec<String> = tokens
        .iter()
        .map(|t| line[t.start..t.end].to_lowercase())
        .collect();

    let mut out = String::with_capacity(line.len());
    let mut prev_byte = 0usize;
    let mut idx = 0usize;
    let mut changed = false;

    while idx < tokens.len() {
        let mut matched_len = 0usize;

        for n in (1..=4).rev() {
            if idx + 2 * n > tokens.len() {
                continue;
            }

            let internal_ok = (0..n.saturating_sub(1)).all(|k| {
                let sep1 = &line[tokens[idx + k].end..tokens[idx + k + 1].start];
                let sep2 = &line[tokens[idx + n + k].end..tokens[idx + n + k + 1].start];
                is_space_only_sep(sep1) && is_space_only_sep(sep2)
            });
            if !internal_ok {
                continue;
            }

            let bridge = &line[tokens[idx + n - 1].end..tokens[idx + n].start];
            if !is_comma_or_space_sep(bridge) {
                continue;
            }

            let words_equal = (0..n).all(|k| lowered[idx + k] == lowered[idx + n + k]);
            if !words_equal {
                continue;
            }

            if !can_collapse_phrase(line, &tokens, &lowered, idx, n) {
                continue;
            }

            matched_len = n;
            break;
        }

        if matched_len > 0 {
            let first_end = tokens[idx + matched_len - 1].end;
            let second_end = tokens[idx + 2 * matched_len - 1].end;
            out.push_str(&line[prev_byte..first_end]);
            prev_byte = second_end;
            idx += 2 * matched_len;
            changed = true;
        } else {
            idx += 1;
        }
    }

    if !changed {
        return (line.to_string(), false);
    }

    out.push_str(&line[prev_byte..]);
    (out, true)
}

fn collapse_line_stutters(line: &str) -> String {
    let mut current = line.to_string();
    for _ in 0..4 {
        let (next, changed) = collapse_stutters_once(&current);
        current = next;
        if !changed {
            break;
        }
    }
    current
}

fn normalize_lookup_word(word: &str) -> String {
    word.to_ascii_lowercase().replace('\u{2019}', "'")
}

fn is_sentence_start_gap(idx: usize, before_text: &str) -> bool {
    idx == 0
        || before_text
            .chars()
            .any(|c| matches!(c, '.' | '?' | '!' | ';' | ':' | '"' | '\u{201c}'))
}

fn strip_english_discourse_fillers(line: &str) -> (String, bool) {
    let tokens = tokenize_line(line);
    if tokens.len() < 2 {
        return (line.to_string(), false);
    }

    let mut out = String::with_capacity(line.len());
    let mut prev_byte = 0usize;
    let mut idx = 0usize;
    let mut pending_cap = false;
    let mut changed = false;

    while idx < tokens.len() {
        let mut strip_pair = false;
        let mut hand_off_cap = false;

        if idx + 1 < tokens.len() {
            let w1 = &line[tokens[idx].start..tokens[idx].end];
            let w2 = &line[tokens[idx + 1].start..tokens[idx + 1].end];
            let mid_sep = &line[tokens[idx].end..tokens[idx + 1].start];

            if is_space_only_sep(mid_sep)
                && is_lowercase_or_initial_cap(w1)
                && is_lowercase_or_initial_cap(w2)
            {
                let before_text = if idx == 0 {
                    &line[..tokens[idx].start]
                } else {
                    &line[tokens[idx - 1].end..tokens[idx].start]
                };
                let after_text = if idx + 2 < tokens.len() {
                    &line[tokens[idx + 1].end..tokens[idx + 2].start]
                } else {
                    &line[tokens[idx + 1].end..]
                };

                let at_sentence_start = is_sentence_start_gap(idx, before_text);
                let preceded_by_comma = before_text
                    .trim_end_matches(is_horizontal_space)
                    .ends_with(',');
                let followed_by_comma = after_text.starts_with(',')
                    || after_text.starts_with("...")
                    || after_text.starts_with('\u{2026}');
                let followed_by_question = after_text.starts_with('?');

                if w1.eq_ignore_ascii_case("you") && w2.eq_ignore_ascii_case("know") {
                    if !followed_by_question {
                        let parenthetical = (preceded_by_comma && followed_by_comma)
                            || (at_sentence_start && followed_by_comma);

                        if parenthetical {
                            strip_pair = true;
                            hand_off_cap = w1.chars().next().is_some_and(char::is_uppercase);
                        } else {
                            let prev_word = if !at_sentence_start && !preceded_by_comma && idx > 0 {
                                Some(normalize_lookup_word(
                                    &line[tokens[idx - 1].start..tokens[idx - 1].end],
                                ))
                            } else {
                                None
                            };

                            let prev_is_just_so = prev_word.as_deref() == Some("so")
                                && idx >= 2
                                && is_space_only_sep(&line[tokens[idx - 2].end..tokens[idx - 1].start])
                                && line[tokens[idx - 2].start..tokens[idx - 2].end]
                                    .eq_ignore_ascii_case("just");

                            let blocked_by_prev = prev_is_just_so
                                || prev_word
                                    .as_deref()
                                    .is_some_and(|w| YOU_KNOW_KEEP_BEFORE.contains(&w));

                            let next_word = if idx + 2 < tokens.len()
                                && !after_text
                                    .chars()
                                    .any(|c| matches!(c, '.' | '?' | '!' | ';' | ':'))
                            {
                                Some(normalize_lookup_word(
                                    &line[tokens[idx + 2].start..tokens[idx + 2].end],
                                ))
                            } else {
                                None
                            };

                            let blocked_by_start = at_sentence_start
                                && (next_word.is_none()
                                    || next_word
                                        .as_deref()
                                        .is_some_and(|w| YOU_KNOW_START_KEEP_AFTER.contains(&w)));

                            if !blocked_by_prev && !blocked_by_start {
                                strip_pair = true;
                                hand_off_cap = w1.chars().next().is_some_and(char::is_uppercase);
                            }
                        }
                    }
                } else if w1.eq_ignore_ascii_case("i") && w2.eq_ignore_ascii_case("mean") {
                    if (preceded_by_comma && followed_by_comma)
                        || (at_sentence_start && followed_by_comma)
                    {
                        strip_pair = true;
                        hand_off_cap = at_sentence_start;
                    }
                }
            }
        }

        if strip_pair {
            let gap = &line[prev_byte..tokens[idx].start];
            if gap.chars().any(|c| matches!(c, '.' | '?' | '!')) {
                pending_cap = false;
            }
            out.push_str(gap);
            if hand_off_cap {
                pending_cap = true;
            }

            let mut next_i = tokens[idx + 1].end;
            let after_phrase = &line[next_i..];
            if after_phrase.starts_with("...") {
                next_i += 3;
            } else if after_phrase.starts_with('\u{2026}') {
                next_i += '\u{2026}'.len_utf8();
            } else if after_phrase.starts_with(',') {
                next_i += 1;
            }

            let after_punct = &line[next_i..];
            let trailing_ws_len = after_punct
                .char_indices()
                .find(|&(_, c)| !is_horizontal_space(c))
                .map(|(off, _)| off)
                .unwrap_or(after_punct.len());
            let after_ws = &after_punct[trailing_ws_len..];
            let next_non_ws = after_ws.chars().next();

            let at_end_or_closing_punct = next_non_ws.is_none()
                || next_non_ws
                    .is_some_and(|c| matches!(c, '.' | '?' | '!' | ',' | ';' | ':' | ')' | ']'));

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
            } else {
                let needs_space = trailing_ws_len > 0
                    && !out.is_empty()
                    && !out.chars().next_back().is_some_and(is_horizontal_space)
                    && !out
                        .chars()
                        .next_back()
                        .is_some_and(|c| matches!(c, '(' | '[' | '"' | '\'' | '\u{201c}' | '\u{2018}'));
                if needs_space {
                    out.push(' ');
                }
                next_i += trailing_ws_len;
            }

            prev_byte = next_i;
            idx += 2;
            changed = true;
            continue;
        }

        if pending_cap {
            let gap = &line[prev_byte..tokens[idx].start];
            if gap.chars().any(|c| matches!(c, '.' | '?' | '!')) {
                pending_cap = false;
                out.push_str(gap);
                out.push_str(&line[tokens[idx].start..tokens[idx].end]);
            } else {
                out.push_str(gap);
                out.push_str(&capitalize_first_char(
                    &line[tokens[idx].start..tokens[idx].end],
                ));
                pending_cap = false;
            }
            prev_byte = tokens[idx].end;
        }

        idx += 1;
    }

    if !changed {
        return (line.to_string(), false);
    }

    out.push_str(&line[prev_byte..]);
    (out, true)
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

fn clean_line(line: &str, lang: FillerLanguage) -> String {
    // Pass 1: Remove spoken single-word fillers ("um", "uh", "erm", etc.).
    let after_fillers = strip_line_fillers(line, lang.fillers());
    // Pass 2: Collapse immediate 1..=4 word stutters and short-phrase repeats.
    let after_stutters = collapse_line_stutters(&after_fillers);
    // Pass 3: Remove safe English discourse fillers ("you know", "I mean") and re-collapse
    // any adjacent stutters uncovered by their removal.
    if lang == FillerLanguage::English {
        let (after_discourse, discourse_changed) =
            strip_english_discourse_fillers(&after_stutters);
        if discourse_changed {
            collapse_line_stutters(&after_discourse)
        } else {
            after_discourse
        }
    } else {
        after_stutters
    }
}

/// Remove spoken filler words (such as "um", "uh", "erm"), immediate stutters /
/// short-phrase repeats, and safe English discourse fillers ("you know", "I mean")
/// while preserving words that merely contain those substrings, grammatical double
/// words, acronyms, hyphenated words, newlines, and sentence-start capitalization.
pub fn strip_filler_words(text: &str, language: Option<&str>) -> String {
    let Some(lang) = language_mode(language) else {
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
                out.push_str(&clean_line(cr_stripped, lang));
                out.push_str("\r\n");
            } else {
                out.push_str(&clean_line(segment, lang));
                out.push('\n');
            }
            start = idx + 1;
        }
    }
    if start <= text.len() {
        out.push_str(&clean_line(&text[start..], lang));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{collapse_line_stutters, strip_filler_words};

    #[test]
    fn strips_english_fillers_and_hands_off_capitalization() {
        assert_eq!(strip_filler_words("Um, please send", None), "Please send");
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
    fn collapses_single_word_and_short_phrase_stutters() {
        assert_eq!(strip_filler_words("the the build", Some("en")), "the build");
        assert_eq!(
            strip_filler_words("The the the build", Some("en")),
            "The build"
        );
        assert_eq!(
            strip_filler_words("and and for for to to a a is is", Some("en")),
            "and for to a is"
        );
        assert_eq!(
            strip_filler_words("We need more, more details.", Some("en")),
            "We need more details."
        );
        assert_eq!(
            strip_filler_words("what the what the speed is", Some("en")),
            "what the speed is"
        );
        assert_eq!(
            strip_filler_words("so yeah so yeah let's ship it", Some("en")),
            "so yeah let's ship it"
        );
        assert_eq!(
            strip_filler_words("so yeah, so yeah, let's ship it", Some("en")),
            "so yeah, let's ship it"
        );
        assert_eq!(
            strip_filler_words("I think I think Alpha is ready", Some("en")),
            "I think Alpha is ready"
        );
        assert_eq!(
            strip_filler_words("can you can you check Staging", Some("en")),
            "can you check Staging"
        );
        assert_eq!(
            collapse_line_stutters("for you know you know"),
            "for you know"
        );
        assert_eq!(
            collapse_line_stutters("you know what the you know what the the speed"),
            "you know what the speed"
        );
        // Filler bridging a stutter gets cleaned first, then stutter collapses.
        assert_eq!(
            strip_filler_words("the um the server and uh and Beta", Some("en")),
            "the server and Beta"
        );
    }

    #[test]
    fn preserves_legitimate_double_words_numbers_and_acronyms() {
        assert_eq!(
            strip_filler_words("All the faith he had had mattered.", Some("en")),
            "All the faith he had had mattered."
        );
        assert_eq!(
            strip_filler_words("I know that that is true.", Some("en")),
            "I know that that is true."
        );
        assert_eq!(
            strip_filler_words("No, no, yes, yes, bye bye, ha ha, blah blah.", Some("en")),
            "No, no, yes, yes, bye bye, ha ha, blah blah."
        );
        assert_eq!(
            strip_filler_words("My my, the result was so-so.", Some("en")),
            "My my, the result was so-so."
        );
        assert_eq!(
            strip_filler_words("Scores are 100 100 and 50, 50 for API API.", Some("en")),
            "Scores are 100 100 and 50, 50 for API API."
        );
        assert_eq!(
            strip_filler_words("Wait. Wait. Check Staging.", Some("en")),
            "Wait. Wait. Check Staging."
        );
    }

    #[test]
    fn strips_english_discourse_fillers_without_breaking_grammar() {
        assert_eq!(
            strip_filler_words("investigate for me you know what the speed is", Some("en")),
            "investigate for me what the speed is"
        );
        assert_eq!(
            strip_filler_words("and you know at which points", Some("en")),
            "and at which points"
        );
        assert_eq!(
            strip_filler_words("and you know just to figure out", Some("en")),
            "and just to figure out"
        );
        assert_eq!(
            strip_filler_words("that's you know decent", Some("en")),
            "that's decent"
        );
        assert_eq!(
            strip_filler_words("expect answers to you know arrive", Some("en")),
            "expect answers to arrive"
        );
        assert_eq!(
            strip_filler_words("In the end, you know, this should work.", Some("en")),
            "In the end, this should work."
        );
        assert_eq!(
            strip_filler_words("You know, we should check Staging.", Some("en")),
            "We should check Staging."
        );
        assert_eq!(
            strip_filler_words("I mean, we should check Alpha.", Some("en")),
            "We should check Alpha."
        );
        assert_eq!(
            strip_filler_words("It works, I mean, most of the time.", Some("en")),
            "It works, most of the time."
        );
        assert_eq!(
            strip_filler_words("That's decent, you know.", Some("en")),
            "That's decent."
        );

        // Grammatical uses of "you know" and "I mean" must stay intact.
        for kept in [
            "Do you know what the speed is?",
            "If you know how it works, tell me.",
            "As you know, Alpha deployed yesterday.",
            "I think you know the answer.",
            "Make sure you know the staging URL.",
            "Just so you know, Beta is green.",
            "You know what?",
            "That's wild, you know?",
            "You know my password.",
            "You know the rules.",
            "What I mean is we should wait.",
            "I mean it.",
            "I mean business.",
        ] {
            assert_eq!(strip_filler_words(kept, Some("en")), kept);
        }
    }

    #[test]
    fn cleans_real_world_messy_voice_transcript() {
        let messy = "Assistant So can you investigate for me you know what the you know what the the speed of the different reasoning levels are and you know at which points they intersect and you know just to figure out which model is and and reasoning effort is good for for you that's you know decent";
        let expected = "Assistant So can you investigate for me what the speed of the different reasoning levels are and at which points they intersect and just to figure out which model is and reasoning effort is good for you that's decent";
        assert_eq!(strip_filler_words(messy, Some("en")), expected);
        assert_eq!(strip_filler_words(messy, None), expected);
    }

    #[test]
    fn preserves_dutch_er_while_stripping_dutch_fillers_and_stutters() {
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
        assert_eq!(
            strip_filler_words("de de server en het het werkt", Some("nl")),
            "de server en het werkt"
        );
        assert_eq!(
            strip_filler_words("ik denk ik denk dat er ruimte is", Some("nl")),
            "ik denk dat er ruimte is"
        );
        // English discourse filler stripping is disabled in Dutch mode.
        assert_eq!(
            strip_filler_words("Dat is you know prima.", Some("nl")),
            "Dat is you know prima."
        );
    }

    #[test]
    fn leaves_other_languages_untouched() {
        let fr = "Um, er, c'est bon, le le test.";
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
            strip_filler_words(
                "First line, um, ok.\nUm, second line.\r\nUh, third.",
                Some("en")
            ),
            "First line, ok.\nSecond line.\r\nThird."
        );
        assert_eq!(
            strip_filler_words("\"Um, hello there\"", Some("en")),
            "\"Hello there\""
        );
        assert_eq!(
            strip_filler_words("\"I mean, hello there\"", Some("en")),
            "\"Hello there\""
        );
        assert_eq!(strip_filler_words("Um, uh...", Some("en")), "");
    }
}
