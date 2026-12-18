pub const MAX_RECOMMENDED_CHARS: usize = 320;

/// Checks spoken text for common voice-unfriendly patterns and returns gentle,
/// non-blocking warnings to print on stderr.
pub fn check_spoken_text(text: &str) -> Vec<String> {
    let mut warnings = Vec::new();

    let char_count = text.chars().count();
    if char_count > MAX_RECOMMENDED_CHARS {
        warnings.push(format!(
            "voxloop warning: spoken message is {char_count} characters (recommended <= {MAX_RECOMMENDED_CHARS}). Keep voice prompts to 1-2 short spoken sentences."
        ));
    }

    if text.contains("```") {
        warnings.push(
            "voxloop warning: spoken message contains markdown code fences (```). Use plain spoken words instead of code blocks."
                .to_string(),
        );
    }

    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_short_spoken_text_has_no_warnings() {
        let warnings = check_spoken_text(
            "Database migration is ready for staging. Should I run it now or wait until morning?",
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn warns_when_text_exceeds_320_chars() {
        let long = "word ".repeat(70); // 350 chars
        let warnings = check_spoken_text(&long);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("350 characters"));
    }

    #[test]
    fn boundary_at_320_chars_does_not_warn() {
        let exact = "a".repeat(MAX_RECOMMENDED_CHARS);
        assert!(check_spoken_text(&exact).is_empty());
        let over = "a".repeat(MAX_RECOMMENDED_CHARS + 1);
        assert_eq!(check_spoken_text(&over).len(), 1);
    }

    #[test]
    fn warns_when_text_contains_code_fence() {
        let msg = "Should I apply this fix?\n```rust\nlet x = 1;\n```";
        let warnings = check_spoken_text(msg);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("code fences"));
    }

    #[test]
    fn warns_on_both_length_and_code_fence() {
        let msg = format!("```sh\n{}\n```", "echo hello; ".repeat(30));
        let warnings = check_spoken_text(&msg);
        assert_eq!(warnings.len(), 2);
    }
}
