//! Safe whole-phrase STT dictionary replacement ("Find & Replace" for recurring transcription errors).

use std::collections::HashSet;
use voxloop_core::{
    DictionaryConfig, DictionaryEntry, MAX_DICTIONARY_ENTRIES, MAX_DICTIONARY_FROM_CHARS,
    MAX_DICTIONARY_TO_CHARS,
};

/// Curated, unambiguous built-in dev terms dictionary (zero everyday English false positives).
pub const BUILTIN_DEV_DICTIONARY: &[(&str, &str)] = &[
    ("anti-gravity", "Antigravity"),
    ("anti gravity", "Antigravity"),
    ("vox loop", "VoxLoop"),
    ("box loop", "VoxLoop"),
    ("fox loop", "VoxLoop"),
    ("boxloop", "VoxLoop"),
    ("foxloop", "VoxLoop"),
    ("open code", "OpenCode"),
    ("claude code", "Claude Code"),
    ("tail scale", "Tailscale"),
    ("prox mox", "Proxmox"),
    ("e v dev", "evdev"),
    ("ev dev", "evdev"),
    ("e v def", "evdev"),
    ("k win", "KWin"),
    ("pipe wire", "PipeWire"),
    ("right alt", "RightAlt"),
    ("write alt", "RightAlt"),
    ("right shift", "RightShift"),
    ("write shift", "RightShift"),
    ("right control", "RightCtrl"),
    ("right ctrl", "RightCtrl"),
    ("git hub", "GitHub"),
    ("git lab", "GitLab"),
    ("type script", "TypeScript"),
    ("java script", "JavaScript"),
    ("web socket", "WebSocket"),
    ("web view", "WebView"),
    ("s q lite", "SQLite"),
    ("sequel lite", "SQLite"),
    ("o n n x", "ONNX"),
    ("whisper cpp", "whisper.cpp"),
    ("llama cpp", "llama.cpp"),
    ("agent bus", "agent-bus"),
];

/// Return the built-in dev terms pack as `DictionaryEntry` values for API/UI inspection.
pub fn builtin_dev_dictionary_entries() -> Vec<DictionaryEntry> {
    BUILTIN_DEV_DICTIONARY
        .iter()
        .map(|&(from, to)| DictionaryEntry {
            from: from.to_string(),
            to: to.to_string(),
            enabled: true,
        })
        .collect()
}

/// Validate and normalize custom dictionary entries before persisting.
pub fn validate_dictionary_entries(
    entries: Vec<DictionaryEntry>,
) -> Result<Vec<DictionaryEntry>, String> {
    if entries.len() > MAX_DICTIONARY_ENTRIES {
        return Err(format!(
            "dictionary supports at most {MAX_DICTIONARY_ENTRIES} custom entries (got {})",
            entries.len()
        ));
    }

    let mut sanitized = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.into_iter().enumerate() {
        let from = entry.from.trim();
        let to = entry.to.trim();

        if from.is_empty() {
            return Err(format!("dictionary entry #{} has an empty 'from' phrase", idx + 1));
        }
        if to.is_empty() {
            return Err(format!("dictionary entry #{} has an empty 'to' replacement", idx + 1));
        }
        if from.chars().any(char::is_control) {
            return Err(format!(
                "dictionary entry #{} 'from' phrase must not contain control characters",
                idx + 1
            ));
        }
        if to.chars().any(char::is_control) {
            return Err(format!(
                "dictionary entry #{} 'to' replacement must not contain control characters",
                idx + 1
            ));
        }
        let from_len = from.chars().count();
        if from_len > MAX_DICTIONARY_FROM_CHARS {
            return Err(format!(
                "dictionary entry #{} 'from' phrase exceeds {MAX_DICTIONARY_FROM_CHARS} characters",
                idx + 1
            ));
        }
        let to_len = to.chars().count();
        if to_len > MAX_DICTIONARY_TO_CHARS {
            return Err(format!(
                "dictionary entry #{} 'to' replacement exceeds {MAX_DICTIONARY_TO_CHARS} characters",
                idx + 1
            ));
        }

        sanitized.push(DictionaryEntry {
            from: from.to_string(),
            to: to.to_string(),
            enabled: entry.enabled,
        });
    }

    Ok(sanitized)
}

fn is_phrase_separator(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\u{00a0}' | '-' | '\u{2010}' | '\u{2011}' | '\u{2013}' | '\u{2014}'
    )
}

/// Split a phrase into lowercased tokens separated by interior whitespace/hyphens.
/// Preserves leading/trailing hyphens on single tokens while normalizing internal
/// whitespace and hyphens so `"anti-gravity"` and `"anti gravity"` share one key.
fn tokenize_phrase(phrase: &str) -> Vec<String> {
    let trimmed = phrase.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let first_non_sep = chars.iter().position(|&(_, c)| !is_phrase_separator(c));
    let last_non_sep = chars.iter().rposition(|&(_, c)| !is_phrase_separator(c));
    let (Some(first_idx), Some(last_idx)) = (first_non_sep, last_non_sep) else {
        return vec![trimmed.to_lowercase()];
    };

    let mut tokens = Vec::new();
    let mut tok_start = 0usize;
    let mut i = first_idx;
    while i <= last_idx {
        let (byte_pos, ch) = chars[i];
        if is_phrase_separator(ch) {
            if byte_pos > tok_start {
                tokens.push(trimmed[tok_start..byte_pos].to_lowercase());
            }
            while i <= last_idx && is_phrase_separator(chars[i].1) {
                i += 1;
            }
            if i <= last_idx {
                tok_start = chars[i].0;
            }
        } else {
            i += 1;
        }
    }
    if tok_start < trimmed.len() {
        tokens.push(trimmed[tok_start..].to_lowercase());
    }
    tokens
}

struct CompiledRule {
    tokens: Vec<String>,
    first_char: char,
    norm_char_len: usize,
    to: String,
    is_custom: bool,
    order: usize,
}

fn compile_rules(config: &DictionaryConfig) -> Vec<CompiledRule> {
    let mut seen_keys: HashSet<Vec<String>> = HashSet::new();
    let mut rules = Vec::new();
    let mut order = 0usize;

    let mut push_rule = |from: &str, to: &str, is_custom: bool| {
        let to_trimmed = to.trim();
        if to_trimmed.is_empty() {
            return;
        }
        let tokens = tokenize_phrase(from);
        if tokens.is_empty() {
            return;
        }
        let Some(first_char) = tokens[0].chars().next() else {
            return;
        };
        if !seen_keys.insert(tokens.clone()) {
            return;
        }
        let norm_char_len = tokens.iter().map(|t| t.chars().count()).sum::<usize>()
            + tokens.len().saturating_sub(1);
        rules.push(CompiledRule {
            tokens,
            first_char,
            norm_char_len,
            to: to_trimmed.to_string(),
            is_custom,
            order,
        });
        order += 1;
    };

    // Custom entries are registered first so they always override built-in entries on identical keys.
    for entry in &config.entries {
        if entry.enabled {
            push_rule(&entry.from, &entry.to, true);
        }
    }

    if config.use_builtin_dev_terms {
        for &(from, to) in BUILTIN_DEV_DICTIONARY {
            push_rule(from, to, false);
        }
    }

    // Longest phrase first; ties broken by token count, then custom priority, then original order.
    rules.sort_by(|a, b| {
        b.norm_char_len
            .cmp(&a.norm_char_len)
            .then_with(|| b.tokens.len().cmp(&a.tokens.len()))
            .then_with(|| b.is_custom.cmp(&a.is_custom))
            .then_with(|| a.order.cmp(&b.order))
    });

    rules
}

fn match_token_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    let mut hay_chars = haystack.char_indices();
    let mut needle_chars = needle_lower.chars();

    let mut matched_end = 0usize;
    loop {
        match needle_chars.next() {
            None => return Some(matched_end),
            Some(nc) => {
                let (idx, hc) = hay_chars.next()?;
                let mut hc_lower = hc.to_lowercase();
                let first_lower = hc_lower.next()?;
                if first_lower != nc {
                    return None;
                }
                for extra in hc_lower {
                    if needle_chars.next()? != extra {
                        return None;
                    }
                }
                matched_end = idx + hc.len_utf8();
            }
        }
    }
}

fn match_rule_at(text: &str, pos: usize, rule: &CompiledRule) -> Option<usize> {
    let mut cursor = pos;
    for (idx, tok) in rule.tokens.iter().enumerate() {
        if idx > 0 {
            let rest = &text[cursor..];
            let mut sep_bytes = 0usize;
            for (b_idx, ch) in rest.char_indices() {
                if is_phrase_separator(ch) {
                    sep_bytes = b_idx + ch.len_utf8();
                } else {
                    break;
                }
            }
            if sep_bytes == 0 {
                return None;
            }
            cursor += sep_bytes;
        }
        let consumed = match_token_ci(&text[cursor..], tok)?;
        cursor += consumed;
    }

    // Strict end boundary: must be end-of-string or followed by a non-alphanumeric char.
    if let Some(next_ch) = text[cursor..].chars().next()
        && next_ch.is_alphanumeric()
    {
        return None;
    }

    Some(cursor)
}

/// Apply configured STT dictionary replacements to `text` in a single non-overlapping pass.
///
/// Rules match case-insensitively on strict word/phrase boundaries only (preceded by start or
/// non-alphanumeric character, followed by end or non-alphanumeric character). Longest phrases
/// take priority, user custom entries override built-in dev terms on identical phrases, and
/// replacement output is never re-matched by subsequent rules.
pub fn apply_dictionary(text: &str, config: &DictionaryConfig) -> String {
    if !config.enabled || text.is_empty() {
        return text.to_string();
    }

    let rules = compile_rules(config);
    if rules.is_empty() {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    let mut pos = 0usize;
    let mut prev_alnum = false;

    while pos < text.len() {
        let rest = &text[pos..];
        let ch = rest.chars().next().expect("pos < text.len()");

        if !prev_alnum {
            let first_lower = ch.to_lowercase().next().unwrap_or(ch);
            let mut matched: Option<(&CompiledRule, usize)> = None;
            for rule in &rules {
                if rule.first_char != first_lower {
                    continue;
                }
                if let Some(end_pos) = match_rule_at(text, pos, rule) {
                    matched = Some((rule, end_pos));
                    break;
                }
            }

            if let Some((rule, end_pos)) = matched {
                out.push_str(&rule.to);
                prev_alnum = text[pos..end_pos]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric);
                pos = end_pos;
                continue;
            }
        }

        out.push(ch);
        prev_alnum = ch.is_alphanumeric();
        pos += ch.len_utf8();
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom_entry(from: &str, to: &str) -> DictionaryEntry {
        DictionaryEntry {
            from: from.to_string(),
            to: to.to_string(),
            enabled: true,
        }
    }

    #[test]
    fn replaces_whole_phrases_and_preserves_punctuation() {
        let cfg = DictionaryConfig::default();
        assert_eq!(
            apply_dictionary("Check anti-gravity, please.", &cfg),
            "Check Antigravity, please."
        );
        assert_eq!(
            apply_dictionary("Check Anti Gravity (and tail scale)!", &cfg),
            "Check Antigravity (and Tailscale)!"
        );
        assert_eq!(
            apply_dictionary(
                "Ask box loop to run open code on prox mox with s q lite and whisper cpp.",
                &cfg
            ),
            "Ask VoxLoop to run OpenCode on Proxmox with SQLite and whisper.cpp."
        );
        assert_eq!(
            apply_dictionary(
                "Hold write alt or right control on k win using e v def and pipe wire.",
                &cfg
            ),
            "Hold RightAlt or RightCtrl on KWin using evdev and PipeWire."
        );
        assert_eq!(
            apply_dictionary("Push type script to git hub via agent bus.", &cfg),
            "Push TypeScript to GitHub via agent-bus."
        );
        assert_eq!(
            apply_dictionary("BoxLoop. There is an issue", &cfg),
            "VoxLoop. There is an issue"
        );
        assert_eq!(
            apply_dictionary("FoxLoop, check status", &cfg),
            "VoxLoop, check status"
        );
    }

    #[test]
    fn zero_false_positive_substrings_and_everyday_english() {
        let cfg = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: true,
            entries: vec![
                custom_entry("box", "Vox"),
                custom_entry("ant", "ANT"),
            ],
        };

        // Everyday words alone must not trigger built-in multi-word rules.
        let untouched = "Please write an open note about anti patterns and onyx stones.";
        assert_eq!(apply_dictionary(untouched, &DictionaryConfig::default()), untouched);

        // Single-word custom rules must NEVER replace inside longer words.
        assert_eq!(
            apply_dictionary("sandbox boxes giant plant box! (ant)", &cfg),
            "sandbox boxes giant plant Vox! (ANT)"
        );

        // "write", "box", "open", "anti" alone stay untouched with default built-ins.
        for solo in ["write", "box", "open", "anti", "scale", "loop", "onyx"] {
            assert_eq!(
                apply_dictionary(solo, &DictionaryConfig::default()),
                solo,
                "expected solo word {solo:?} to remain untouched"
            );
        }
    }

    #[test]
    fn longest_phrase_first_and_single_pass_no_chaining() {
        let cfg = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: false,
            entries: vec![
                custom_entry("main", "MAIN"),
                custom_entry("main claw", "Main Claude"),
                custom_entry("alpha", "beta"),
                custom_entry("beta", "gamma"),
            ],
        };

        // Longer phrase wins over shorter prefix.
        assert_eq!(
            apply_dictionary("Send to main claw and main.", &cfg),
            "Send to Main Claude and MAIN."
        );

        // Single pass: "alpha" -> "beta" does NOT re-enter "beta" -> "gamma".
        assert_eq!(
            apply_dictionary("alpha then beta", &cfg),
            "beta then gamma"
        );
    }

    #[test]
    fn user_custom_entry_overrides_builtin_on_same_phrase() {
        let cfg = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: true,
            entries: vec![
                custom_entry("anti gravity", "AntiG-Custom"),
                custom_entry("git hub", "GH"),
            ],
        };

        // Matches both space and hyphen variants using the user's override.
        assert_eq!(
            apply_dictionary("Open anti-gravity and anti gravity on git hub.", &cfg),
            "Open AntiG-Custom and AntiG-Custom on GH."
        );
    }

    #[test]
    fn respects_disabled_master_builtin_and_individual_entry_flags() {
        let entries = vec![
            custom_entry("main claw", "Main Claude"),
            DictionaryEntry {
                from: "side kick".to_string(),
                to: "Sidekick".to_string(),
                enabled: false,
            },
        ];

        // 1. Master disabled -> nothing changes.
        let master_off = DictionaryConfig {
            enabled: false,
            use_builtin_dev_terms: true,
            entries: entries.clone(),
        };
        assert_eq!(
            apply_dictionary("Check anti-gravity with main claw and side kick.", &master_off),
            "Check anti-gravity with main claw and side kick."
        );

        // 2. Built-in disabled -> only enabled custom entries apply.
        let builtin_off = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: false,
            entries: entries.clone(),
        };
        assert_eq!(
            apply_dictionary("Check anti-gravity with main claw and side kick.", &builtin_off),
            "Check anti-gravity with Main Claude and side kick."
        );

        // 3. Built-in enabled, individual entry disabled -> disabled custom entry skipped.
        let individual_off = DictionaryConfig {
            enabled: true,
            use_builtin_dev_terms: true,
            entries,
        };
        assert_eq!(
            apply_dictionary("Check anti-gravity with main claw and side kick.", &individual_off),
            "Check Antigravity with Main Claude and side kick."
        );
    }

    #[test]
    fn validates_entry_limits_and_trims_fields() {
        let ok = validate_dictionary_entries(vec![custom_entry("  main claw  ", " Main Claude ")])
            .unwrap();
        assert_eq!(ok[0].from, "main claw");
        assert_eq!(ok[0].to, "Main Claude");

        assert!(validate_dictionary_entries(vec![custom_entry("   ", "Main Claude")]).is_err());
        assert!(validate_dictionary_entries(vec![custom_entry("main claw", "   ")]).is_err());
        assert!(
            validate_dictionary_entries(vec![custom_entry(
                &"a".repeat(MAX_DICTIONARY_FROM_CHARS + 1),
                "ok"
            )])
            .is_err()
        );
        assert!(
            validate_dictionary_entries(vec![custom_entry(
                "ok",
                &"b".repeat(MAX_DICTIONARY_TO_CHARS + 1)
            )])
            .is_err()
        );

        let too_many: Vec<DictionaryEntry> = (0..=MAX_DICTIONARY_ENTRIES)
            .map(|i| custom_entry(&format!("term {i}"), &format!("Term{i}")))
            .collect();
        assert!(validate_dictionary_entries(too_many).is_err());
    }
}
