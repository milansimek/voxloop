use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tracing::{debug, warn};
use voxloop_core::{DispatchCandidate, DispatchMatchResponse, HarnessKind, RoutableSession};

const MAX_CANDIDATES: usize = 5;
const EXPLICIT_CLAUSE_MIN_LEXICAL: u32 = 30;
const DIRECT_CLAUSE_MIN_LEXICAL: u32 = 40;
const IMPLICIT_MULTI_TOKEN_MIN_LEXICAL: u32 = 85;
const IMPLICIT_SINGLE_TOKEN_MIN_LEXICAL: u32 = 55;
const AMBIGUOUS_LEXICAL_MARGIN: u32 = 15;
const IMPLICIT_MAX_OPENING_TOKENS: usize = 6;
const ACTIVE_NOTIFY_WINDOW_SECS: u64 = 60;
const ACTIVE_NOTIFY_FALLBACK_SCORE: u32 = 250;
const DEFAULT_TARGET_MIN_SCORE: u32 = 100;
const SOLE_SESSION_MIN_SCORE: u32 = 50;

const TARGET_FILLER_WORDS: &[&str] = &[
    "the", "session", "agent", "project", "tab", "a", "an", "my", "our", "this", "that", "thats",
    "its", "im", "dont", "cant", "wont", "lets", "youre", "theyre", "hes", "shes", "whats",
    "heres", "theres",
];

/// Generic workspace directory names that must never receive fuzzy/phonetic project bonuses
/// (or match bare punctuation-split openers without an explicit lead-in).
const GENERIC_PROJECT_NAMES: &[&str] = &[
    "scratch",
    "tmp",
    "home",
    "workspace",
    "work",
    "code",
    "dev",
    "projects",
    "src",
];

fn is_generic_project_name(name: &str) -> bool {
    GENERIC_PROJECT_NAMES.contains(&name.trim().to_ascii_lowercase().as_str())
}

/// Conversational lead-ins stripped before address extraction (longest phrases first).
const CONVERSATIONAL_LEAD_INS: &[&str] = &[
    "oh yeah", "oh well", "all right", "alright", "please", "hello", "okay", "yeah", "well",
    "umm", "hey", "and", "ok", "oh", "yo", "hi", "uh", "um", "so",
];

/// Pure greeting and hesitation lead-ins permitted at the start of a bare session-switch
/// utterance (excludes affirmative/action words like "okay", "alright", "oh yeah", "please").
const BARE_GREETING_LEAD_INS: &[&str] = &["hello", "umm", "hey", "yo", "hi", "uh", "um"];

/// Pure hesitation and address-wrapper tokens allowed alongside matched session tokens in a
/// bare session-switch utterance (e.g. "The VoxLoop session", "My Growth Dashboard tab").
const BARE_ADDRESS_WRAPPER_WORDS: &[&str] = &[
    "um", "uh", "umm", "the", "session", "agent", "project", "tab", "my", "our",
];

/// Spoken self-correction pivots detected within the opening clause (longest phrases first).
const SELF_CORRECTION_PIVOTS: &[&[&str]] = &[
    &["actually", "no", "wait"],
    &["no", "i", "mean"],
    &["no", "wait"],
    &["wait", "no"],
    &["no", "sorry"],
    &["sorry", "no"],
    &["i", "mean"],
    &["actually"],
    &["sorry"],
];

/// Prepositions that introduce body content mentions (e.g. "dictionaries for Antagravity",
/// "getting them in the web app") rather than opening addressees.
const CONTENT_PREPOSITIONS: &[&str] = &[
    "for", "about", "with", "from", "into", "in", "on", "at", "of",
];

const FALLBACK_STOPWORDS: &[&str] = &[
    "a", "an", "the", "to", "of", "in", "on", "at", "for", "and", "or", "is", "are", "was",
    "were", "be", "been", "being", "it", "its", "this", "that", "these", "those", "them", "they",
    "their", "please", "can", "could", "would", "should", "you", "we", "i", "m", "me", "my",
    "our", "your", "with", "from", "about", "into", "if", "whether", "just", "now", "hey", "hi",
    "hello", "yo", "oh", "ok", "okay", "yeah", "yes", "no", "well", "uh", "um", "umm", "so",
    "some", "like", "here", "there", "then", "also", "really", "maybe", "actually", "sorry",
    "wait", "think", "need", "want", "getting", "seems", "work", "working", "send", "tell",
    "message", "ask", "check", "fix", "add", "update", "run", "why", "what", "how", "when",
    "where", "thats", "im", "dont", "cant", "wont", "lets", "youre", "theyre", "hes", "shes",
    "whats", "heres", "theres",
];

/// Everyday English words and conversational openers that must never fuzzy-match a session
/// name in 1-word direct addresses (`DirectPeriod` / `DirectVocative`) or trailing vocatives.
const DIRECT_FUZZY_STOPWORDS: &[&str] = &[
    "alright", "thanks", "thank", "right", "first", "second", "third", "next", "last", "finally",
    "sure", "listen", "great", "good", "nice", "true", "false", "fine", "still", "know", "mean",
    "totally", "deal", "gotcha", "details", "awesome", "cool", "perfect", "exactly", "basically",
    "honestly", "anyway", "anyways", "look", "done", "nope", "yep", "yup", "morning", "evening",
    "afternoon", "excuse", "pardon", "sounds", "looks", "works", "worked", "better", "best",
    "worse", "worst", "wrong", "correct", "clear", "weird", "ready", "almost", "already", "always",
    "never", "later", "soon", "again", "before", "after", "since", "while", "because", "though",
    "however", "instead", "probably", "definitely", "obviously", "clearly", "simply", "seriously",
    "hopefully", "interesting", "understand", "understood", "agreed", "agree", "remember",
    "forget", "forgot", "wonder", "guess", "suppose", "believe", "quick", "short", "small",
    "large", "start", "stop", "hold", "keep", "open", "close", "help", "show", "note", "going",
    "doing", "coming", "trying", "making", "saying",
];

fn is_direct_fuzzy_stopword(word: &str) -> bool {
    FALLBACK_STOPWORDS.contains(&word) || DIRECT_FUZZY_STOPWORDS.contains(&word)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtractionKind {
    Explicit,
    DirectVocative,
    DirectPeriod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FuzzyMode {
    None,
    DirectPeriod,
    DirectVocative,
    Explicit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FuzzyMatchPolicy {
    None,
    TightDirect,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExtractedClause {
    kind: ExtractionKind,
    address_phrase: String,
    body: String,
}

#[derive(Debug, Clone)]
struct ScoredCandidate {
    candidate: DispatchCandidate,
    lexical_score: u32,
    matched_tokens: usize,
    matched_first_token: bool,
    matched_nickname: bool,
    max_matched_token_len: usize,
    matched_query_tokens: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct DispatchLlmConfig<'a> {
    pub base_url: &'a str,
    pub model: &'a str,
    pub api_key: Option<&'a str>,
    pub timeout_ms: u64,
}

/// Match a spoken transcript against currently routable sessions with full Stage-1 rules
/// and Stage-3 unaddressed fallback (`active_notify_peer` -> `default_target` -> sole listening session).
pub fn match_dispatch_at_with_fallback(
    transcript: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
    default_target: Option<&str>,
    active_notify_peer: Option<&str>,
    active_notify_age_secs: Option<u64>,
) -> DispatchMatchResponse {
    let stage1 = match_dispatch_at(transcript, sessions, now);
    apply_unaddressed_fallback(
        stage1,
        transcript,
        sessions,
        now,
        default_target,
        active_notify_peer,
        active_notify_age_secs,
    )
}

/// Fallback routing for unaddressed speech (`resp.matched.is_none()`) after Stage-1 rules
/// (and optional Stage-2 LLM) did not find a match. Never sets `explicit_address = true`.
///
/// Priority order:
/// 1. Active recent `active_notify_peer` (within `ACTIVE_NOTIFY_WINDOW_SECS`, still in `sessions`)
/// 2. Configured `default_target` (only when matched cleanly and unambiguously in `sessions`)
/// 3. Sole listening session (when `sessions.len() == 1 && sessions[0].listening`)
/// 4. Otherwise keep `matched: None` (`routed_by: Some("none")`) — never pick arbitrarily from
///    an equal-score baseline tie.
pub fn apply_unaddressed_fallback(
    mut resp: DispatchMatchResponse,
    transcript: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
    default_target: Option<&str>,
    active_notify_peer: Option<&str>,
    active_notify_age_secs: Option<u64>,
) -> DispatchMatchResponse {
    let trimmed = transcript.trim();
    if resp.matched.is_some() || trimmed.is_empty() || sessions.is_empty() {
        return resp;
    }

    // Priority 1: Active recent notification sender (within 60s, still present in sessions).
    if let Some(notify_candidate) =
        resolve_active_notify_candidate(sessions, now, active_notify_peer, active_notify_age_secs)
    {
        return promote_unaddressed_candidate(resp, notify_candidate, trimmed, "active_notify");
    }

    // Priority 2: Configured default catch-all target (only when matched cleanly in sessions).
    if let Some(raw_default) = default_target.map(str::trim).filter(|s| !s.is_empty())
        && let Some(default_candidate) = resolve_default_target_candidate(raw_default, sessions, now)
    {
        return promote_unaddressed_candidate(resp, default_candidate, trimmed, "default");
    }

    // Priority 3: Sole listening session when only 1 session exists.
    if sessions.len() == 1 && sessions[0].listening {
        let mut sole_candidate = score_one_session(&[], &sessions[0], now, FuzzyMode::None).candidate;
        sole_candidate.score = sole_candidate.score.max(SOLE_SESSION_MIN_SCORE);
        sole_candidate.reason = "sole listening session".to_string();
        return promote_unaddressed_candidate(resp, sole_candidate, trimmed, "sole_session");
    }

    // Priority 4: Unmatched — never silently pick an arbitrary session from a baseline tie.
    resp.matched = None;
    resp.cleaned_body = trimmed.to_string();
    resp.explicit_address = false;
    resp.routed_by = Some("none".to_string());
    for cand in &mut resp.candidates {
        if cand.reason.starts_with("fallback candidate") {
            cand.reason = if cand.session.listening {
                "No session named and no clear default target; listening".to_string()
            } else {
                "No session named and no clear default target".to_string()
            };
        }
    }
    resp
}

fn promote_unaddressed_candidate(
    mut resp: DispatchMatchResponse,
    promoted: DispatchCandidate,
    trimmed: &str,
    routed_by: &str,
) -> DispatchMatchResponse {
    let mut candidates = Vec::with_capacity(MAX_CANDIDATES);
    candidates.push(promoted.clone());
    for cand in resp.candidates {
        if cand.session.id != promoted.session.id && cand.session.peer != promoted.session.peer {
            candidates.push(cand);
            if candidates.len() >= MAX_CANDIDATES {
                break;
            }
        }
    }
    resp.matched = Some(promoted);
    resp.candidates = candidates;
    resp.address_phrase = None;
    resp.cleaned_body = trimmed.to_string();
    resp.explicit_address = false;
    resp.routed_by = Some(routed_by.to_string());
    resp
}

fn resolve_active_notify_candidate(
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
    active_notify_peer: Option<&str>,
    active_notify_age_secs: Option<u64>,
) -> Option<DispatchCandidate> {
    let peer = active_notify_peer.map(str::trim).filter(|s| !s.is_empty())?;
    let age_secs = active_notify_age_secs.filter(|&age| age <= ACTIVE_NOTIFY_WINDOW_SECS)?;
    let session = sessions.iter().find(|s| s.peer.eq_ignore_ascii_case(peer))?;
    let mut cand = score_one_session(&[], session, now, FuzzyMode::None).candidate;
    cand.score = cand.score.max(ACTIVE_NOTIFY_FALLBACK_SCORE);
    cand.reason = format!("recent notification ({age_secs}s ago)");
    Some(cand)
}

fn resolve_default_target_candidate(
    raw_default: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
) -> Option<DispatchCandidate> {
    let default_tokens = merge_compound_tokens(strip_target_fillers(&tokenize(raw_default)));

    // 1. Exact case-insensitive peer match.
    if let Some(session) = sessions
        .iter()
        .find(|s| s.peer.eq_ignore_ascii_case(raw_default))
    {
        let mut cand = score_one_session(&default_tokens, session, now, FuzzyMode::Explicit).candidate;
        cand.score = cand.score.max(DEFAULT_TARGET_MIN_SCORE);
        cand.reason = format!("default session ({raw_default})");
        return Some(cand);
    }

    // 2. Unique exact case-insensitive match on nickname, title, or project.
    let exact_label_matches: Vec<&RoutableSession> = sessions
        .iter()
        .filter(|s| {
            s.nickname
                .as_deref()
                .is_some_and(|n| n.trim().eq_ignore_ascii_case(raw_default))
                || s.title
                    .as_deref()
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case(raw_default))
                || s.project.trim().eq_ignore_ascii_case(raw_default)
        })
        .collect();
    if exact_label_matches.len() == 1 {
        let session = exact_label_matches[0];
        let mut cand = score_one_session(&default_tokens, session, now, FuzzyMode::Explicit).candidate;
        cand.score = cand.score.max(DEFAULT_TARGET_MIN_SCORE);
        cand.reason = format!("default session ({raw_default})");
        return Some(cand);
    }

    // 3. Clean, unambiguous lexical match covering every non-filler token of default_target.
    //    Rejects partial-token hijacks (e.g. "Main Antigravity" or "agy-main-ws" matching
    //    unrelated `agy-*` sessions only on "antigravity"/"agy" while the default is absent)
    //    and rejects ambiguous ties across multiple sessions.
    let mut unique_tokens: Vec<&str> = Vec::new();
    for tok in &default_tokens {
        if !unique_tokens.contains(&tok.as_str()) {
            unique_tokens.push(tok.as_str());
        }
    }
    if unique_tokens.is_empty() {
        return None;
    }

    let scored = score_sessions(&default_tokens, sessions, now, FuzzyMode::Explicit);
    let best = scored.first()?;
    if best.lexical_score < DIRECT_CLAUSE_MIN_LEXICAL
        || best.matched_tokens < unique_tokens.len()
        || is_ambiguous_tie(&scored)
    {
        return None;
    }

    let mut cand = best.candidate.clone();
    cand.reason = format!("default session ({raw_default})");
    Some(cand)
}

pub fn match_dispatch_at(
    transcript: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
) -> DispatchMatchResponse {
    let trimmed = transcript.trim();
    if trimmed.is_empty() || sessions.is_empty() {
        return DispatchMatchResponse {
            matched: None,
            candidates: Vec::new(),
            address_phrase: None,
            cleaned_body: trimmed.to_string(),
            explicit_address: false,
            routed_by: Some("none".to_string()),
        };
    }

    // 1. Check for spoken self-correction pivots in the opening ~10 words
    //    (e.g. "Main no wait, voxloop. Can you help?"). Only accept an explicit/direct
    //    leading address or bare session switch after the pivot so discourse words like
    //    "Scotty, actually, I think you started the Three.js session..." keep "Scotty,".
    if let Some(after_pivot) = extract_after_self_correction(trimmed)
        && let Some(resp) = match_clause_or_opening(after_pivot, trimmed, sessions, now, true)
    {
        return resp;
    }

    // 2. Match against the normal opening (after stripping conversational lead-ins).
    if let Some(resp) = match_clause_or_opening(trimmed, trimmed, sessions, now, false) {
        return resp;
    }

    // 3. No confident match: return top ranked fallback candidates without matching.
    let opening_tokens = extract_opening_non_filler_tokens(strip_conversational_lead_ins(trimmed));
    let scored = score_sessions(&opening_tokens, sessions, now, FuzzyMode::None);
    let candidates: Vec<DispatchCandidate> = scored
        .into_iter()
        .take(MAX_CANDIDATES)
        .map(|s| s.candidate)
        .collect();

    DispatchMatchResponse {
        matched: None,
        candidates,
        address_phrase: None,
        cleaned_body: trimmed.to_string(),
        explicit_address: false,
        routed_by: Some("none".to_string()),
    }
}

fn match_clause_or_opening(
    working_input: &str,
    original_trimmed: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
    require_explicit_or_bare: bool,
) -> Option<DispatchMatchResponse> {
    let stripped = strip_conversational_lead_ins(working_input);

    // Try explicit lead-ins ("send to", "tell", "message", "ask", "hey") or direct address
    // ("VoxLoop, ...", "Yo box loop, ...").
    if let Some(extracted) = extract_leading_clause(working_input, stripped) {
        let query_tokens =
            merge_compound_tokens(strip_target_fillers(&tokenize(&extracted.address_phrase)));
        if !query_tokens.is_empty() {
            let fuzzy_mode = match extracted.kind {
                ExtractionKind::Explicit => FuzzyMode::Explicit,
                ExtractionKind::DirectVocative => FuzzyMode::DirectVocative,
                ExtractionKind::DirectPeriod => FuzzyMode::DirectPeriod,
            };
            let scored = score_sessions(&query_tokens, sessions, now, fuzzy_mode);
            if let Some(best) = scored.first() {
                let passes = match extracted.kind {
                    ExtractionKind::Explicit => best.lexical_score >= EXPLICIT_CLAUSE_MIN_LEXICAL,
                    ExtractionKind::DirectVocative | ExtractionKind::DirectPeriod => {
                        best.lexical_score >= DIRECT_CLAUSE_MIN_LEXICAL
                            && best.matched_tokens * 2 >= query_tokens.len()
                    }
                };
                if passes {
                    let candidates: Vec<DispatchCandidate> = scored
                        .iter()
                        .take(MAX_CANDIDATES)
                        .map(|s| s.candidate.clone())
                        .collect();
                    if is_ambiguous_tie(&scored) {
                        return Some(DispatchMatchResponse {
                            matched: None,
                            candidates,
                            address_phrase: Some(extracted.address_phrase),
                            cleaned_body: original_trimmed.to_string(),
                            explicit_address: false,
                            routed_by: Some("none".to_string()),
                        });
                    }
                    let matched = candidates.first().cloned();
                    let cleaned_body = extracted.body.trim().to_string();
                    return Some(DispatchMatchResponse {
                        matched,
                        candidates,
                        address_phrase: Some(extracted.address_phrase),
                        cleaned_body,
                        explicit_address: true,
                        routed_by: Some("rules".to_string()),
                    });
                }
            }
        }
    }

    // Unpunctuated opening exact nickname or unique non-stopword title address followed by body
    // (e.g. "Beacon I've signed in the other one now.", "And Beacon so yeah...").
    if !require_explicit_or_bare
        && let Some(resp) =
            match_unpunctuated_opening_address(stripped, original_trimmed, sessions, now)
    {
        return Some(resp);
    }

    // Implicit opening-clause match ONLY (first 6 non-filler tokens before any content preposition).
    // Handles unpunctuated openings like "Main anti-gravity yeah please check..." while never
    // letting late body mentions (e.g. "...nice if agents can send..." matching "Agent Bus")
    // outrank or falsely tie a session that matched the very first opening token ("VoxLoop ...").
    let opening_tokens = extract_opening_non_filler_tokens(stripped);
    if !opening_tokens.is_empty() {
        let scored = score_sessions(&opening_tokens, sessions, now, FuzzyMode::None);
        let opening_scored: Vec<ScoredCandidate> = scored
            .iter()
            .filter(|s| s.matched_first_token)
            .cloned()
            .collect();
        if let Some(best) = opening_scored.first() {
            let strong_multi = best.matched_tokens >= 2
                && best.lexical_score >= IMPLICIT_MULTI_TOKEN_MIN_LEXICAL;
            let strong_opening_single = best.matched_tokens == 1
                && best.max_matched_token_len >= 5
                && best.lexical_score >= IMPLICIT_SINGLE_TOKEN_MIN_LEXICAL;
            let strong_opening_nickname = best.matched_nickname && best.lexical_score >= 95;

            if strong_multi || strong_opening_single || strong_opening_nickname {
                let is_bare = is_bare_session_address(working_input, best);
                if require_explicit_or_bare && !is_bare {
                    return None;
                }
                let candidates: Vec<DispatchCandidate> = opening_scored
                    .iter()
                    .take(MAX_CANDIDATES)
                    .map(|s| s.candidate.clone())
                    .collect();
                if is_ambiguous_tie(&opening_scored) {
                    return Some(DispatchMatchResponse {
                        matched: None,
                        candidates,
                        address_phrase: None,
                        cleaned_body: original_trimmed.to_string(),
                        explicit_address: false,
                        routed_by: Some("none".to_string()),
                    });
                }
                let matched = candidates.first().cloned();
                let (address_phrase, cleaned_body) = if is_bare {
                    (Some(original_trimmed.to_string()), String::new())
                } else {
                    (None, original_trimmed.to_string())
                };
                return Some(DispatchMatchResponse {
                    matched,
                    candidates,
                    address_phrase,
                    cleaned_body,
                    explicit_address: true,
                    routed_by: Some("rules".to_string()),
                });
            }
        }
    }

    // Trailing vocative fallback (", <1-2 words>[.!?]?", e.g. "Can you check the build, VoxLoop?").
    if !require_explicit_or_bare
        && let Some(resp) = match_trailing_vocative(original_trimmed, sessions, now)
    {
        return Some(resp);
    }

    None
}

fn match_unpunctuated_opening_address(
    stripped: &str,
    original_trimmed: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
) -> Option<DispatchMatchResponse> {
    let words = word_spans(stripped);
    if words.len() < 2 {
        return None;
    }
    let (_, w0_end, w0_raw) = words[0];
    // Require a clean unpunctuated alphanumeric token so punctuated forms like
    // "VoxLoop? Check the build." or contractions stay untouched.
    if w0_raw.is_empty() || !w0_raw.chars().all(char::is_alphanumeric) {
        return None;
    }
    let w0_lower = w0_raw.to_ascii_lowercase();
    if is_direct_fuzzy_stopword(&w0_lower) || is_generic_project_name(&w0_lower) {
        return None;
    }
    let body = stripped[w0_end..].trim_start();
    if body.is_empty() {
        return None;
    }

    let query = vec![w0_lower.clone()];
    let scored = score_sessions(&query, sessions, now, FuzzyMode::None);
    let best = scored.first()?;

    let is_exact_nickname = best
        .candidate
        .session
        .nickname
        .as_deref()
        .is_some_and(|nick| {
            let ntoks = tokenize(nick);
            ntoks.len() == 1 && ntoks[0] == w0_lower
        });

    let body_word_count = words.len() - 1;
    let is_unique_exact_title =
        if !is_exact_nickname && w0_lower.len() >= 5 && body_word_count >= 2 {
            let best_title_tokens = best
                .candidate
                .session
                .title
                .as_deref()
                .map(tokenize)
                .unwrap_or_default();
            let next_word = words[1]
                .2
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase();
            let next_continues_title =
                !next_word.is_empty() && best_title_tokens.iter().any(|t| t == &next_word);
            let exact_title_hit = best_title_tokens.iter().any(|t| t == &w0_lower);
            if exact_title_hit && !next_continues_title {
                let best_listening = best.candidate.session.listening;
                let exact_title_holders = sessions
                    .iter()
                    .filter(|s| !best_listening || s.listening)
                    .filter(|s| {
                        s.title
                            .as_deref()
                            .map(tokenize)
                            .is_some_and(|toks| toks.iter().any(|t| t == &w0_lower))
                    })
                    .count();
                exact_title_holders == 1
            } else {
                false
            }
        } else {
            false
        };

    if !is_exact_nickname && !is_unique_exact_title {
        return None;
    }

    let candidates: Vec<DispatchCandidate> = scored
        .iter()
        .take(MAX_CANDIDATES)
        .map(|s| s.candidate.clone())
        .collect();
    if is_ambiguous_tie(&scored) {
        return Some(DispatchMatchResponse {
            matched: None,
            candidates,
            address_phrase: Some(w0_raw.to_string()),
            cleaned_body: original_trimmed.to_string(),
            explicit_address: false,
            routed_by: Some("none".to_string()),
        });
    }

    Some(DispatchMatchResponse {
        matched: candidates.first().cloned(),
        candidates,
        address_phrase: Some(w0_raw.to_string()),
        cleaned_body: body.to_string(),
        explicit_address: true,
        routed_by: Some("rules".to_string()),
    })
}

/// Extract a trailing comma-separated vocative `", <1-2 words>[.!?]?"` from the end of an
/// utterance, returning `(address_phrase, cleaned_body)` with ending punctuation preserved.
fn extract_trailing_vocative(input: &str) -> Option<(String, String)> {
    let trimmed = input.trim();
    let comma_idx = trimmed.rfind(',')?;
    let before_comma = trimmed[..comma_idx].trim_end();
    if !before_comma.chars().any(char::is_alphanumeric) {
        return None;
    }
    let before_lower = before_comma.to_ascii_lowercase();
    if CONVERSATIONAL_LEAD_INS.contains(&before_lower.as_str()) {
        return None;
    }

    let after_comma = trimmed[comma_idx + 1..].trim();
    if after_comma.is_empty() {
        return None;
    }

    let phrase_end = after_comma
        .trim_end_matches(|c: char| matches!(c, '.' | '!' | '?'))
        .len();
    let phrase = after_comma[..phrase_end].trim();
    let trailing_punct = &after_comma[phrase_end..];

    if phrase.is_empty()
        || phrase
            .chars()
            .any(|c| matches!(c, '.' | '!' | '?' | ':' | ';' | '\n'))
    {
        return None;
    }

    let word_count = phrase.split_whitespace().count();
    if !(1..=2).contains(&word_count) {
        return None;
    }

    let cleaned_body = if trailing_punct.is_empty() || before_comma.ends_with(['.', '!', '?']) {
        before_comma.to_string()
    } else {
        format!("{before_comma}{trailing_punct}")
    };

    Some((phrase.to_string(), cleaned_body))
}

fn match_trailing_vocative(
    original_trimmed: &str,
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
) -> Option<DispatchMatchResponse> {
    let (phrase, cleaned_body) = extract_trailing_vocative(original_trimmed)?;
    let query_tokens = merge_compound_tokens(strip_target_fillers(&tokenize(&phrase)));
    if query_tokens.is_empty()
        || query_tokens
            .iter()
            .any(|tok| is_direct_fuzzy_stopword(tok))
        || (query_tokens.len() == 1 && is_generic_project_name(&query_tokens[0]))
    {
        return None;
    }

    let scored = score_sessions(&query_tokens, sessions, now, FuzzyMode::DirectVocative);
    let best = scored.first()?;
    if best.lexical_score < DIRECT_CLAUSE_MIN_LEXICAL || best.matched_tokens < query_tokens.len() {
        return None;
    }

    if is_ambiguous_tie(&scored) {
        return None;
    }

    let candidates: Vec<DispatchCandidate> = scored
        .iter()
        .take(MAX_CANDIDATES)
        .map(|s| s.candidate.clone())
        .collect();

    Some(DispatchMatchResponse {
        matched: candidates.first().cloned(),
        candidates,
        address_phrase: Some(phrase),
        cleaned_body,
        explicit_address: true,
        routed_by: Some("rules".to_string()),
    })
}

fn is_ambiguous_tie(scored: &[ScoredCandidate]) -> bool {
    let Some(best) = scored.first() else {
        return false;
    };
    if best.candidate.session.listening {
        // Prefer a live listening session over stale non-listening sessions:
        // only treat as ambiguous if another listening session is within the lexical margin.
        return scored[1..].iter().any(|other| {
            other.candidate.session.listening
                && other.lexical_score > 0
                && best.lexical_score.saturating_sub(other.lexical_score)
                    < AMBIGUOUS_LEXICAL_MARGIN
        });
    }
    let Some(second) = scored.get(1) else {
        return false;
    };
    second.lexical_score > 0
        && best.lexical_score.saturating_sub(second.lexical_score) < AMBIGUOUS_LEXICAL_MARGIN
}

/// Optional Stage-2 OpenAI-compatible LLM router for ambiguous or semantic transcripts
/// when Stage-1 rules did not produce a high-confidence match.
/// Strictly validates that any returned `peer` exists in `sessions`. Returns `None` on
/// timeout, HTTP/JSON error, invalid peer, or explicit `peer: null` so callers seamlessly
/// fall back to Stage-1 / default target.
pub async fn match_dispatch_via_llm(
    cfg: &DispatchLlmConfig<'_>,
    transcript: &str,
    sessions: &[RoutableSession],
    active_notify_peer: Option<&str>,
    active_notify_age_secs: Option<u64>,
    stage1: &DispatchMatchResponse,
) -> Option<DispatchMatchResponse> {
    let base_url = cfg.base_url.trim().trim_end_matches('/');
    let model = cfg.model.trim();
    if base_url.is_empty() || model.is_empty() || sessions.is_empty() {
        return None;
    }

    let timeout_ms = cfg.timeout_ms.max(50);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
        .ok()?;

    let session_list: Vec<serde_json::Value> = sessions
        .iter()
        .map(|s| {
            let mut obj = json!({
                "peer": s.peer,
                "title": s.title,
                "project": s.project,
                "harness": s.harness.as_str(),
                "listening": s.listening,
            });
            if let Some(ref nickname) = s.nickname {
                obj["nickname"] = json!(nickname);
            }
            obj
        })
        .collect();

    let system_prompt = "You route spoken voice transcripts to one of the live coding agent sessions. \
Return ONLY a JSON object with keys: \"peer\" (exact peer string from sessions, or null if the message is unaddressed/generic), \
\"explicit_address\" (boolean: true ONLY if the speaker explicitly named or referenced a specific session, false if inferred from active_notify_peer or null), \
\"cleaned_body\" (the transcript with any opening addressee removed, \"\" if the speaker ONLY named a session with no message body, or the original transcript if unaddressed), \
\"reason\" (short explanation). Never invent a peer that is not in the sessions list.";

    let user_payload = json!({
        "transcript": transcript.trim(),
        "active_notify_peer": active_notify_peer,
        "active_notify_age_secs": active_notify_age_secs,
        "sessions": session_list,
    });

    let body = json!({
        "model": model,
        "temperature": 0,
        "response_format": { "type": "json_object" },
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_payload.to_string() },
        ]
    });

    let endpoint = format!("{base_url}/chat/completions");
    let mut req = client.post(&endpoint).json(&body);
    if let Some(key) = cfg.api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            warn!(error = %err, endpoint = %endpoint, "Stage-2 dispatch LLM request failed; falling back");
            return None;
        }
    };

    if !resp.status().is_success() {
        warn!(status = %resp.status(), endpoint = %endpoint, "Stage-2 dispatch LLM returned non-2xx; falling back");
        return None;
    }

    #[derive(Deserialize)]
    struct ChatChoice {
        message: ChatMessage,
    }
    #[derive(Deserialize)]
    struct ChatMessage {
        content: Option<String>,
    }
    #[derive(Deserialize)]
    struct ChatResponse {
        choices: Vec<ChatChoice>,
    }
    #[derive(Deserialize)]
    struct LlmDecision {
        #[serde(default)]
        peer: Option<String>,
        #[serde(default)]
        explicit_address: bool,
        #[serde(default)]
        cleaned_body: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    }

    let parsed: ChatResponse = match resp.json().await {
        Ok(v) => v,
        Err(err) => {
            warn!(error = %err, "Stage-2 dispatch LLM response JSON decode failed; falling back");
            return None;
        }
    };

    let raw_content = parsed
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message.content)?;
    let json_text = strip_markdown_json_fence(&raw_content);

    let decision: LlmDecision = match serde_json::from_str(json_text) {
        Ok(d) => d,
        Err(err) => {
            warn!(error = %err, "Stage-2 dispatch LLM decision JSON parse failed; falling back");
            return None;
        }
    };

    let peer = decision.peer.as_deref().map(str::trim).filter(|p| !p.is_empty())?;
    let Some(session) = sessions.iter().find(|s| s.peer == peer) else {
        warn!(peer = %peer, "Stage-2 dispatch LLM returned peer outside live allow-list; ignoring");
        return None;
    };

    let reason = decision
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "LLM semantic match".to_string());

    let matched_candidate = DispatchCandidate {
        session: session.clone(),
        score: 150,
        reason,
    };

    let mut candidates = Vec::with_capacity(MAX_CANDIDATES);
    candidates.push(matched_candidate.clone());
    for cand in &stage1.candidates {
        if cand.session.id != matched_candidate.session.id
            && cand.session.peer != matched_candidate.session.peer
        {
            candidates.push(cand.clone());
            if candidates.len() >= MAX_CANDIDATES {
                break;
            }
        }
    }

    let (address_phrase, cleaned_body) = match decision.cleaned_body.as_deref().map(str::trim) {
        Some("") if decision.explicit_address => {
            (Some(transcript.trim().to_string()), String::new())
        }
        Some(body) if !body.is_empty() => (None, body.to_string()),
        _ => (None, transcript.trim().to_string()),
    };

    debug!(
        peer = %session.peer,
        explicit_address = decision.explicit_address,
        "Stage-2 dispatch LLM routed transcript"
    );

    Some(DispatchMatchResponse {
        matched: Some(matched_candidate),
        candidates,
        address_phrase,
        cleaned_body,
        explicit_address: decision.explicit_address,
        routed_by: Some("llm".to_string()),
    })
}

fn strip_markdown_json_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        let rest = rest.trim_start_matches(['\r', '\n']);
        if let Some(body) = rest.strip_suffix("```") {
            return body.trim();
        }
    }
    trimmed
}

/// Strip leading conversational fillers (`"yo"`, `"hi"`, `"hey"`, `"okay"`, `"oh yeah"`, etc.),
/// allowing trailing commas/punctuation and repeating up to 4 times.
fn strip_conversational_lead_ins(input: &str) -> &str {
    strip_lead_in_phrases(input, CONVERSATIONAL_LEAD_INS)
}

/// Strip only pure greeting/hesitation lead-ins (`"hey"`, `"hi"`, `"hello"`, `"yo"`, `"um"`,
/// `"uh"`, `"umm"`) so affirmative/action lead-ins (`"okay"`, `"alright"`, `"oh yeah"`, `"please"`)
/// are never silently discarded as a bare session switch.
fn strip_bare_greeting_lead_ins(input: &str) -> &str {
    strip_lead_in_phrases(input, BARE_GREETING_LEAD_INS)
}

fn strip_lead_in_phrases<'a>(input: &'a str, phrases: &[&str]) -> &'a str {
    let mut current = input.trim_start();
    for _ in 0..4 {
        let mut matched = false;
        for &phrase in phrases {
            if let Some(after) = strip_lead_in_phrase(current, phrase) {
                current = after;
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }
    current
}

fn has_second_sentence_with_words(input: &str) -> bool {
    let trimmed = input.trim();
    for (idx, ch) in trimmed.char_indices() {
        let is_break = matches!(ch, '\n' | '!' | '?')
            || (ch == '.' && {
                let next = idx + 1;
                next == trimmed.len() || trimmed[next..].starts_with(char::is_whitespace)
            });
        if is_break {
            let rest = &trimmed[idx + ch.len_utf8()..];
            return rest.chars().any(char::is_alphanumeric);
        }
    }
    false
}

/// Returns `true` when the entire utterance contains ONLY the matched session address
/// (plus optional leading greetings like `"hey"`/`"hi"` and pure address-wrapper tokens like
/// `"the"`, `"session"`, `"agent"`, `"project"`, `"tab"`, `"my"`, `"our"`, and trailing
/// punctuation) with no message body, no content prepositions, and no second sentence.
fn is_bare_session_address(working_input: &str, best: &ScoredCandidate) -> bool {
    if best.matched_query_tokens.is_empty() {
        return false;
    }
    let after_greetings = strip_bare_greeting_lead_ins(working_input).trim();
    if after_greetings.is_empty() || has_second_sentence_with_words(after_greetings) {
        return false;
    }

    let all_tokens = merge_compound_tokens(tokenize(after_greetings));
    if all_tokens.is_empty()
        || all_tokens
            .iter()
            .any(|tok| CONTENT_PREPOSITIONS.contains(&tok.as_str()))
    {
        return false;
    }

    let mut matched_count = 0usize;
    for tok in &all_tokens {
        if best.matched_query_tokens.iter().any(|m| m == tok) {
            matched_count += 1;
        } else if BARE_ADDRESS_WRAPPER_WORDS.contains(&tok.as_str()) {
            continue;
        } else {
            return false;
        }
    }

    matched_count > 0
}

fn strip_lead_in_phrase<'a>(input: &'a str, phrase: &str) -> Option<&'a str> {
    let trimmed = input.trim_start();
    if trimmed.len() < phrase.len() {
        return None;
    }
    let head = trimmed.get(..phrase.len())?;
    if !head.eq_ignore_ascii_case(phrase) {
        return None;
    }
    let after = &trimmed[phrase.len()..];
    let first = after.chars().next()?;
    if first.is_whitespace() {
        Some(after.trim_start())
    } else if matches!(first, ',' | '!' | '.' | ':' | '—' | '–') {
        let rest = after[first.len_utf8()..].trim_start();
        if rest.is_empty() { None } else { Some(rest) }
    } else {
        None
    }
}

/// Detect spoken self-correction pivots (e.g. `"no wait"`, `"wait no"`, `"actually"`, `"sorry"`,
/// `"i mean"`) within the opening ~10 words and return the remainder after the pivot.
fn extract_after_self_correction(input: &str) -> Option<&str> {
    let words = word_spans(input);
    let search_len = words.len().min(12);
    if search_len < 3 {
        return None;
    }

    let cleaned: Vec<String> = words[..search_len]
        .iter()
        .map(|(_, _, w)| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_ascii_lowercase()
        })
        .collect();

    // Scan for the latest pivot starting within words[1..=10] so chained corrections
    // ("Main, wait no, actually voxloop...") use the final correction.
    let mut best_after_byte: Option<usize> = None;
    let max_start = search_len.min(10);
    for pos in 1..max_start {
        for &pivot in SELF_CORRECTION_PIVOTS {
            let end_pos = pos + pivot.len();
            if end_pos <= search_len
                && cleaned[pos..end_pos]
                    .iter()
                    .zip(pivot.iter())
                    .all(|(a, b)| a == b)
            {
                best_after_byte = Some(words[end_pos - 1].1);
                break;
            }
        }
    }

    let after_byte = best_after_byte?;
    let rest = input[after_byte..]
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';' | '!' | '-' | '—' | '–')
        });
    if rest.is_empty() { None } else { Some(rest) }
}

fn word_spans(input: &str) -> Vec<(usize, usize, &str)> {
    let mut words = Vec::new();
    let mut in_word = false;
    let mut start = 0;

    for (idx, ch) in input.char_indices() {
        if ch.is_whitespace() {
            if in_word {
                words.push((start, idx, &input[start..idx]));
                in_word = false;
            }
        } else if !in_word {
            start = idx;
            in_word = true;
        }
    }
    if in_word {
        words.push((start, input.len(), &input[start..]));
    }
    words
}

fn extract_leading_clause(raw_input: &str, stripped_input: &str) -> Option<ExtractedClause> {
    // Check explicit command lead-ins on the stripped input first (handles "Okay, tell ops...",
    // "Please send this to...", "Hey, ask billing...").
    if let Some(clause) = extract_explicit_lead_in(stripped_input) {
        return Some(clause);
    }
    // Check "hey <target>, <body>" on raw_input in case "hey" was stripped as a conversational lead-in.
    if let Some(rest) = strip_ci_prefix_word(raw_input, "hey") {
        let rest = rest.strip_prefix(',').map(str::trim_start).unwrap_or(rest);
        let rest = strip_conversational_lead_ins(rest);
        if let Some(clause) = split_target_and_body(rest, 5, &[], ExtractionKind::Explicit) {
            return Some(clause);
        }
    }
    extract_direct_address(stripped_input)
}

fn extract_explicit_lead_in(input: &str) -> Option<ExtractedClause> {
    let working = strip_ci_prefix_word(input, "please").unwrap_or(input);

    // 1. "send (this |a message |message )?to <target>..."
    for prefix in [
        "send this to",
        "send a message to",
        "send message to",
        "send to",
    ] {
        if let Some(rest) = strip_ci_prefix_word(working, prefix) {
            return split_target_and_body(
                rest,
                6,
                &[("to", false), ("that", false), ("saying", false)],
                ExtractionKind::Explicit,
            );
        }
    }

    // 2. "tell <target>( to|:|,| that) <body>"
    if let Some(rest) = strip_ci_prefix_word(working, "tell") {
        return split_target_and_body(
            rest,
            6,
            &[("to", false), ("that", false), ("saying", false)],
            ExtractionKind::Explicit,
        );
    }

    // 3. "message <target>[: ,.-] <body>"
    if let Some(rest) = strip_ci_prefix_word(working, "message") {
        return split_target_and_body(
            rest,
            6,
            &[("to", false), ("that", false), ("saying", false)],
            ExtractionKind::Explicit,
        );
    }

    // 4. "ask <target>( to|:|,| if) <body>"
    if let Some(rest) = strip_ci_prefix_word(working, "ask") {
        return split_target_and_body(
            rest,
            6,
            &[
                ("to", false),
                ("if", true),
                ("whether", true),
                ("that", false),
            ],
            ExtractionKind::Explicit,
        );
    }

    // 5. "hey <target>[,:] <body>" (also tolerating "hey, <target>, <body>")
    if let Some(rest) = strip_ci_prefix_word(working, "hey") {
        let rest = rest.strip_prefix(',').map(str::trim_start).unwrap_or(rest);
        return split_target_and_body(rest, 5, &[], ExtractionKind::Explicit);
    }

    None
}

fn extract_direct_address(input: &str) -> Option<ExtractedClause> {
    split_target_and_body(input, 5, &[], ExtractionKind::DirectVocative)
}

/// Strip a case-insensitive leading phrase if followed by whitespace (or comma for "hey,").
fn strip_ci_prefix_word<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let trimmed = input.trim_start();
    if trimmed.len() < prefix.len() {
        return None;
    }
    let head = trimmed.get(..prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let after = &trimmed[prefix.len()..];
    let first = after.chars().next()?;
    if first.is_whitespace() {
        Some(after.trim_start())
    } else if prefix == "hey" && first == ',' {
        Some(after)
    } else {
        None
    }
}

/// Split `<target>` and `<body>` from `rest`, preferring an early punctuation delimiter
/// (`:`, `,`, `.` followed by whitespace, ` - `, ` — `, ` – `, `\n`) within `max_target_words`,
/// and otherwise splitting on one of the given connector words (`(word, keep_in_body)`).
fn split_target_and_body(
    rest: &str,
    max_target_words: usize,
    connectors: &[(&str, bool)],
    kind: ExtractionKind,
) -> Option<ExtractedClause> {
    let rest = rest.trim_start();
    if rest.is_empty() {
        return None;
    }

    // First look for an early punctuation delimiter before the target exceeds max_target_words.
    if let Some((target, body, is_period)) = split_on_punctuation(rest, max_target_words) {
        let resolved_kind = if kind == ExtractionKind::DirectVocative && is_period {
            ExtractionKind::DirectPeriod
        } else {
            kind
        };
        return Some(ExtractedClause {
            kind: resolved_kind,
            address_phrase: target,
            body,
        });
    }

    // Next look for an explicit connector word (e.g. "tell ops to check logs").
    if !connectors.is_empty()
        && let Some((target, body)) = split_on_connector(rest, max_target_words, connectors)
    {
        return Some(ExtractedClause {
            kind,
            address_phrase: target,
            body,
        });
    }

    None
}

fn split_on_punctuation(rest: &str, max_target_words: usize) -> Option<(String, String, bool)> {
    let bytes = rest.as_bytes();
    for (idx, ch) in rest.char_indices() {
        let split_end = match ch {
            ':' | ',' | '\n' | '!' => Some((idx + ch.len_utf8(), false)),
            '.' => {
                // Only treat `.` as a clause break when followed by whitespace (avoiding `v1.2`).
                let next_idx = idx + 1;
                if next_idx < bytes.len() && rest[next_idx..].starts_with(char::is_whitespace) {
                    Some((next_idx, true))
                } else {
                    None
                }
            }
            '-' | '—' | '–' => {
                // Only treat dash as a delimiter when surrounded by whitespace (avoiding `billing-api`).
                let prev_ws = idx > 0 && rest[..idx].ends_with(char::is_whitespace);
                let next_idx = idx + ch.len_utf8();
                let next_ws = next_idx < bytes.len()
                    && rest[next_idx..].starts_with(char::is_whitespace);
                if prev_ws && next_ws {
                    Some((next_idx, false))
                } else {
                    None
                }
            }
            _ => None,
        };

        if let Some((after_idx, is_period)) = split_end {
            let target = rest[..idx].trim();
            let body = rest[after_idx..].trim();
            let word_count = target.split_whitespace().count();
            if word_count >= 1 && word_count <= max_target_words && !body.is_empty() {
                return Some((target.to_string(), body.to_string(), is_period));
            }
            // Stop scanning past the first sentence break.
            break;
        }
    }
    None
}

fn split_on_connector(
    rest: &str,
    max_target_words: usize,
    connectors: &[(&str, bool)],
) -> Option<(String, String)> {
    let words = word_spans(rest);

    // Check words[1..=max_target_words] as potential connector tokens.
    let limit = words.len().min(max_target_words + 1);
    for &(w_start, w_end, word) in &words[1..limit] {
        let clean = word.trim_matches(|c: char| !c.is_alphanumeric());
        if let Some(&(_, keep_in_body)) = connectors
            .iter()
            .find(|(conn, _)| clean.eq_ignore_ascii_case(conn))
        {
            let target = rest[..w_start].trim();
            let body = if keep_in_body {
                rest[w_start..].trim()
            } else {
                rest[w_end..].trim()
            };
            if !target.is_empty() && !body.is_empty() {
                return Some((target.to_string(), body.to_string()));
            }
        }
    }

    None
}

fn extract_first_sentence(input: &str) -> &str {
    for (idx, ch) in input.char_indices() {
        if matches!(ch, '\n' | '!' | '?') {
            return input[..idx].trim();
        }
        if ch == '.' {
            let next = idx + 1;
            if next == input.len() || input[next..].starts_with(char::is_whitespace) {
                return input[..idx].trim();
            }
        }
    }
    input.trim()
}

/// Extract up to `IMPLICIT_MAX_OPENING_TOKENS` non-filler tokens from the opening clause of the
/// first sentence, stopping immediately at any content preposition (`"for"`, `"in"`, `"about"`,
/// `"with"`, etc.) so body mentions like `"dictionaries for Antagravity"` or `"in the web app"`
/// never leak into implicit addressee matching.
fn extract_opening_non_filler_tokens(input: &str) -> Vec<String> {
    let first_sentence = extract_first_sentence(input);
    let raw_merged = merge_compound_tokens(tokenize(first_sentence));
    let mut out = Vec::with_capacity(IMPLICIT_MAX_OPENING_TOKENS);
    for tok in raw_merged {
        if CONTENT_PREPOSITIONS.contains(&tok.as_str()) {
            break;
        }
        if FALLBACK_STOPWORDS.contains(&tok.as_str()) {
            continue;
        }
        out.push(tok);
        if out.len() >= IMPLICIT_MAX_OPENING_TOKENS {
            break;
        }
    }
    out
}

fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if matches!(ch, '\'' | '\u{2019}')
            && !current.is_empty()
            && chars.peek().is_some_and(|next| next.is_alphabetic())
        {
            // Keep English contractions merged ("that's" -> "thats", "don't" -> "dont",
            // "I'm" -> "im") instead of splitting into orphan single-letter tokens like "s"/"t".
            continue;
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn strip_target_fillers(tokens: &[String]) -> Vec<String> {
    tokens
        .iter()
        .filter(|tok| !TARGET_FILLER_WORDS.contains(&tok.as_str()))
        .cloned()
        .collect()
}

/// Collapse multi-word harness splits (`"anti gravity"`, `"open code"`, `"claude code"`)
/// and minimal 3-letter acronym STT spellings (`"agi"` -> `"agy"`).
fn merge_compound_tokens(tokens: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if i + 1 < tokens.len() {
            let pair = (tokens[i].as_str(), tokens[i + 1].as_str());
            if let Some(merged) = match pair {
                ("anti", "gravity") | ("anta", "gravity") | ("ante", "gravity") => {
                    Some("antigravity")
                }
                ("open", "code") => Some("opencode"),
                ("claude", "code") | ("claud", "code") | ("clawed", "code") => Some("claude"),
                _ => None,
            } {
                out.push(merged.to_string());
                i += 2;
                continue;
            }
        }
        let normalized = match tokens[i].as_str() {
            "agi" | "aggie" | "agee" => "agy",
            other => other,
        };
        out.push(normalized.to_string());
        i += 1;
    }
    out
}

/// Damerau-Levenshtein (optimal string alignment) distance on ASCII/char slices.
fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }

    let mut d = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in d.iter_mut().enumerate().take(m + 1) {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate().take(n + 1) {
        *cell = j;
    }

    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            let mut best = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1
                && j > 1
                && a_chars[i - 1] == b_chars[j - 2]
                && a_chars[i - 2] == b_chars[j - 1]
            {
                best = best.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = best;
        }
    }

    d[m][n]
}

/// Compact Metaphone-style consonant skeleton for fast STT phonetic matching.
/// Collapses voiced/unvoiced pairs (`d/t`, `f/v`, `b/p`, `s/z`, `m/n` nasals) and silent letters
/// while preserving leading vowel class.
fn phonetic_key(word: &str) -> String {
    let bytes: Vec<u8> = word
        .bytes()
        .filter(|b| b.is_ascii_alphabetic())
        .map(|b| b.to_ascii_lowercase())
        .collect();
    if bytes.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(bytes.len());
    let mut push_dedup = |c: char| {
        if !out.ends_with(c) {
            out.push(c);
        }
    };

    let mut i = 0;
    if matches!(bytes[0], b'a' | b'e' | b'i' | b'o' | b'u' | b'y') {
        push_dedup('A');
        i = 1;
    } else if bytes.len() >= 2 {
        match (bytes[0], bytes[1]) {
            (b'k', b'n') | (b'g', b'n') | (b'p', b'n') | (b'w', b'r') => i = 1,
            (b'w', b'h') => {
                push_dedup('W');
                i = 2;
            }
            _ => {}
        }
    }

    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        match b {
            b'a' | b'e' | b'i' | b'o' | b'u' | b'y' | b'h' => {
                i += 1;
            }
            b'w' => {
                if i == 0 {
                    push_dedup('W');
                }
                i += 1;
            }
            b'p' if next == Some(b'h') => {
                push_dedup('F');
                i += 2;
            }
            b'c' if next == Some(b'h') => {
                push_dedup('S');
                i += 2;
            }
            b's' if next == Some(b'h') => {
                push_dedup('S');
                i += 2;
            }
            b't' if next == Some(b'h') => {
                push_dedup('T');
                i += 2;
            }
            b'c' if next == Some(b'k') => {
                push_dedup('K');
                i += 2;
            }
            b'c' => {
                if matches!(next, Some(b'e' | b'i' | b'y')) {
                    push_dedup('S');
                } else {
                    push_dedup('K');
                }
                i += 1;
            }
            b'g' => {
                if matches!(next, Some(b'e' | b'i' | b'y')) {
                    push_dedup('J');
                } else {
                    push_dedup('K');
                }
                i += 1;
            }
            b'q' | b'k' => {
                push_dedup('K');
                i += 1;
            }
            b'x' => {
                push_dedup('K');
                push_dedup('S');
                i += 1;
            }
            b's' | b'z' => {
                push_dedup('S');
                i += 1;
            }
            b'd' | b't' => {
                push_dedup('T');
                i += 1;
            }
            b'f' | b'v' => {
                push_dedup('F');
                i += 1;
            }
            b'b' | b'p' => {
                push_dedup('P');
                i += 1;
            }
            b'm' | b'n' => {
                push_dedup('N');
                i += 1;
            }
            b'l' => {
                push_dedup('L');
                i += 1;
            }
            b'r' => {
                push_dedup('R');
                i += 1;
            }
            b'j' => {
                push_dedup('J');
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    out
}

/// Check whether two tokens match phonetically or by small Damerau-Levenshtein edit distance.
fn is_phonetic_or_edit_match(query: &str, target: &str) -> bool {
    let qlen = query.len();
    let tlen = target.len();
    if qlen < 4 || tlen < 4 {
        return false;
    }

    let max_len = qlen.max(tlen);
    let raw_dist = damerau_levenshtein(query, target);
    if (max_len >= 5 && raw_dist <= 1) || (max_len >= 7 && raw_dist <= 2) {
        return true;
    }

    let qk = phonetic_key(query);
    let tk = phonetic_key(target);
    if qk.is_empty() || tk.is_empty() {
        return false;
    }

    // Exact consonant skeleton match (e.g. "clot"/"cloud" -> "claude" [KLT],
    // "antegravity" -> "antigravity" [ANTKRFT]).
    if qk == tk && qk.len() >= 3 {
        return true;
    }

    // Close consonant skeleton sharing the same opening phonetic letter(s)
    // (e.g. "claw" [KL] / "class" [KLS] -> "claude" [KLT];
    //       "antagonity" [ANTKNT] -> "antigravity" [ANTKRFT]).
    if qk.as_bytes()[0] == tk.as_bytes()[0] {
        let pdist = damerau_levenshtein(&qk, &tk);
        let pmax = qk.len().max(tk.len());
        if pdist == 1
            && pmax >= 3
            && qk.len() >= 2
            && tk.len() >= 2
            && qk.as_bytes()[..2] == tk.as_bytes()[..2]
        {
            return true;
        }
        if pdist <= 2 && pmax >= 6 && qk.len() >= 5 && tk.len() >= 5 {
            return true;
        }
    }

    false
}

/// Tight edit/phonetic matcher for 1-word direct addresses (`"Etlas, ..."`, `"Beakon. ..."`,
/// `"Voxlub. ..."`, `"Kortex. ..."`) and trailing vocatives.
/// Rejects everyday English stopwords, enforces a tight length ratio, and requires:
/// - `damerau_levenshtein <= 1` for 4–5 char tokens
/// - `damerau_levenshtein <= 2` or exact consonant skeleton (`len >= 4`, `dist <= 3`) for >= 6 char tokens
fn is_tight_direct_fuzzy_match(query: &str, target: &str) -> bool {
    let qlen = query.len();
    let tlen = target.len();
    if qlen < 4 || tlen < 4 || is_direct_fuzzy_stopword(query) {
        return false;
    }

    let min_len = qlen.min(tlen);
    let max_len = qlen.max(tlen);
    if min_len * 4 < max_len * 3 {
        return false;
    }

    let raw_dist = damerau_levenshtein(query, target);
    if max_len <= 5 {
        return raw_dist <= 1;
    }
    if raw_dist <= 2 {
        return true;
    }

    let qk = phonetic_key(query);
    let tk = phonetic_key(target);
    !qk.is_empty() && qk == tk && qk.len() >= 4 && raw_dist <= 3
}

/// Phonetic/edit similarity for joined multi-word target phrases (e.g. "box loop" -> "voxloop",
/// "fox loop" -> "voxloop", "vov loop" -> "voxloop"). Returns bonus points if matched.
fn joined_phrase_fuzzy_bonus(query_joined: &str, target_joined: &str, exact_phonetic_pts: u32, near_phonetic_pts: u32) -> u32 {
    if query_joined.len() < 6 || target_joined.len() < 6 {
        return 0;
    }
    let max_len = query_joined.len().max(target_joined.len());
    let min_len = query_joined.len().min(target_joined.len());
    if min_len * 3 < max_len * 2 {
        return 0;
    }

    let qk = phonetic_key(query_joined);
    let tk = phonetic_key(target_joined);
    if qk.len() >= 4 && tk.len() >= 4 {
        if qk == tk {
            return exact_phonetic_pts;
        }
        let pdist = damerau_levenshtein(&qk, &tk);
        let pmax = qk.len().max(tk.len());
        if pdist == 1 && pmax >= 5 {
            return near_phonetic_pts;
        }
        if pdist <= 2 && pmax >= 7 && qk.as_bytes()[0] == tk.as_bytes()[0] {
            return near_phonetic_pts;
        }
    }

    let raw_dist = damerau_levenshtein(query_joined, target_joined);
    if (raw_dist <= 1 && max_len >= 6) || (raw_dist <= 2 && max_len >= 8) {
        return near_phonetic_pts;
    }

    0
}

fn score_sessions(
    query_tokens: &[String],
    sessions: &[RoutableSession],
    now: DateTime<Utc>,
    fuzzy_mode: FuzzyMode,
) -> Vec<ScoredCandidate> {
    let mut scored: Vec<ScoredCandidate> = sessions
        .iter()
        .map(|session| score_one_session(query_tokens, session, now, fuzzy_mode))
        .collect();

    scored.sort_by(|a, b| {
        b.candidate
            .score
            .cmp(&a.candidate.score)
            .then_with(|| b.lexical_score.cmp(&a.lexical_score))
            .then_with(|| b.candidate.session.listening.cmp(&a.candidate.session.listening))
            .then_with(|| {
                b.candidate
                    .session
                    .last_seen_at
                    .cmp(&a.candidate.session.last_seen_at)
            })
            .then_with(|| a.candidate.session.peer.cmp(&b.candidate.session.peer))
    });

    scored
}

fn score_one_session(
    query_tokens: &[String],
    session: &RoutableSession,
    now: DateTime<Utc>,
    fuzzy_mode: FuzzyMode,
) -> ScoredCandidate {
    let nickname_tokens = session
        .nickname
        .as_deref()
        .map(tokenize)
        .unwrap_or_default();
    let project_tokens = tokenize(&session.project);
    let project_is_generic = is_generic_project_name(&session.project);
    let title_tokens = session
        .title
        .as_deref()
        .map(tokenize)
        .unwrap_or_default();
    let peer_tokens = tokenize(&session.peer);
    let mut harness_tokens = vec![session.harness.as_str().to_string()];
    if session.harness == HarnessKind::Agy {
        harness_tokens.push("antigravity".to_string());
    }

    let mut lexical_score: u32 = 0;
    let mut matched_tokens: usize = 0;
    let mut matched_first_token = false;
    let mut matched_nickname = false;
    let mut max_matched_token_len: usize = 0;
    let mut matched_terms: Vec<String> = Vec::new();
    let mut best_field: Option<&'static str> = None;
    let mut best_field_score: u32 = 0;

    // Deduplicate query tokens while preserving order so repeated words do not inflate scores.
    let mut unique_query: Vec<&str> = Vec::new();
    for qt in query_tokens {
        if !unique_query.contains(&qt.as_str()) {
            unique_query.push(qt.as_str());
        }
    }

    let is_target_clause = fuzzy_mode != FuzzyMode::None;
    let allow_full_fuzzy = fuzzy_mode == FuzzyMode::Explicit;
    let allow_tight_direct_fuzzy = matches!(
        fuzzy_mode,
        FuzzyMode::DirectVocative | FuzzyMode::DirectPeriod
    ) && unique_query.len() == 1
        && unique_query[0].len() >= 4
        && !is_direct_fuzzy_stopword(unique_query[0]);
    let name_proj_title_fuzzy = if allow_full_fuzzy {
        FuzzyMatchPolicy::Full
    } else if allow_tight_direct_fuzzy {
        FuzzyMatchPolicy::TightDirect
    } else {
        FuzzyMatchPolicy::None
    };
    let peer_harness_fuzzy = if allow_full_fuzzy {
        FuzzyMatchPolicy::Full
    } else {
        FuzzyMatchPolicy::None
    };
    let mut matched_flags = vec![false; unique_query.len()];

    for (idx, &qt) in unique_query.iter().enumerate() {
        let project_score = if project_is_generic {
            // Generic workspace directory names ("scratch", "tmp", "home", "workspace", ...)
            // only match via exact token inside explicit lead-ins ("Hey scratch, ..."), never
            // via prefix/substring/fuzzy or bare punctuation-split openers.
            if allow_full_fuzzy && project_tokens.iter().any(|ft| ft == qt) {
                60
            } else {
                0
            }
        } else {
            match_field_score(
                qt,
                &project_tokens,
                60,
                40,
                40,
                28,
                name_proj_title_fuzzy,
                false,
            )
        };

        let peer_score = match_field_score(
            qt,
            &peer_tokens,
            50,
            34,
            35,
            24,
            peer_harness_fuzzy,
            true,
        );

        let candidates = [
            (
                "name",
                match_nickname_score(qt, &nickname_tokens, name_proj_title_fuzzy),
            ),
            ("project", project_score),
            (
                "title",
                match_field_score(
                    qt,
                    &title_tokens,
                    55,
                    36,
                    38,
                    28,
                    name_proj_title_fuzzy,
                    false,
                ),
            ),
            ("peer", peer_score),
            (
                "harness",
                match_field_score(
                    qt,
                    &harness_tokens,
                    40,
                    28,
                    34,
                    24,
                    peer_harness_fuzzy,
                    false,
                ),
            ),
        ];

        if let Some((field, pts)) = candidates
            .into_iter()
            .filter(|(_, pts)| *pts > 0)
            .max_by_key(|(_, pts)| *pts)
        {
            lexical_score = lexical_score.saturating_add(pts);
            matched_tokens += 1;
            matched_flags[idx] = true;
            if idx == 0 {
                matched_first_token = true;
            }
            if field == "name" {
                matched_nickname = true;
            }
            max_matched_token_len = max_matched_token_len.max(qt.len());
            matched_terms.push(qt.to_string());
            if pts > best_field_score {
                best_field_score = pts;
                best_field = Some(field);
            }
        }
    }

    // For multi-word direct addresses (comma/colon or period) where at least one token already
    // matched cleanly without fuzzy (e.g. "Main claw, ...", "Grow dashboards. ..."), allow
    // phonetic/edit disambiguation on remaining non-stopword tokens against nickname, harness,
    // non-generic project, and title.
    if matches!(
        fuzzy_mode,
        FuzzyMode::DirectVocative | FuzzyMode::DirectPeriod
    ) && unique_query.len() >= 2
        && matched_tokens >= 1
    {
        for (idx, &qt) in unique_query.iter().enumerate() {
            if matched_flags[idx] || FALLBACK_STOPWORDS.contains(&qt) {
                continue;
            }
            let project_disambig = if project_is_generic {
                0
            } else {
                match_field_score(
                    qt,
                    &project_tokens,
                    60,
                    40,
                    40,
                    28,
                    FuzzyMatchPolicy::Full,
                    false,
                )
            };
            let disambig_candidates = [
                (
                    "name",
                    match_nickname_score(qt, &nickname_tokens, FuzzyMatchPolicy::Full),
                ),
                ("project", project_disambig),
                (
                    "title",
                    match_field_score(
                        qt,
                        &title_tokens,
                        55,
                        36,
                        38,
                        28,
                        FuzzyMatchPolicy::Full,
                        false,
                    ),
                ),
                (
                    "harness",
                    match_field_score(
                        qt,
                        &harness_tokens,
                        40,
                        28,
                        34,
                        24,
                        FuzzyMatchPolicy::Full,
                        false,
                    ),
                ),
            ];
            if let Some((field, pts)) = disambig_candidates
                .into_iter()
                .filter(|(_, pts)| *pts > 0)
                .max_by_key(|(_, pts)| *pts)
            {
                lexical_score = lexical_score.saturating_add(pts);
                matched_tokens += 1;
                matched_flags[idx] = true;
                if idx == 0 {
                    matched_first_token = true;
                }
                if field == "name" {
                    matched_nickname = true;
                }
                max_matched_token_len = max_matched_token_len.max(qt.len());
                matched_terms.push(qt.to_string());
                if pts > best_field_score {
                    best_field_score = pts;
                    best_field = Some(field);
                }
            }
        }
    }

    // Bonus for full joined phrase match (exact or phonetic, e.g. "vox loop" / "box loop" /
    // "fox loop" vs "voxloop" / "VoxLoop").
    if is_target_clause && !unique_query.is_empty() {
        let query_joined = unique_query.concat();
        let non_harness_joined: String = unique_query
            .iter()
            .filter(|qt| {
                match_field_score(
                    qt,
                    &harness_tokens,
                    40,
                    28,
                    34,
                    24,
                    FuzzyMatchPolicy::Full,
                    false,
                ) == 0
            })
            .copied()
            .collect();
        let nickname_joined = nickname_tokens.concat();
        let project_joined = project_tokens.concat();
        let peer_joined = peer_tokens.concat();
        let title_joined = title_tokens.concat();

        if !query_joined.is_empty() {
            let project_phrase = if (!project_is_generic || allow_full_fuzzy)
                && query_joined == project_joined
            {
                Some(query_joined.as_str())
            } else if (!project_is_generic || allow_full_fuzzy)
                && !non_harness_joined.is_empty()
                && non_harness_joined != query_joined
                && non_harness_joined == project_joined
            {
                Some(non_harness_joined.as_str())
            } else {
                None
            };

            if !nickname_joined.is_empty() && query_joined == nickname_joined {
                lexical_score = lexical_score.saturating_add(95);
                matched_tokens = unique_query.len();
                matched_flags.fill(true);
                matched_nickname = true;
                best_field = Some("name");
            } else if let Some(phrase) = project_phrase {
                lexical_score = lexical_score.saturating_add(80);
                // When multiple sessions share the same project repo (e.g. "mobile-designer"),
                // break ties in favor of the session whose own title or peer name also matches
                // the spoken address (e.g. "Mobile designer 3D" / "Cloud Mobile Designer" vs
                // "Designer Magento integration").
                if phrase.len() >= 4 && !title_joined.is_empty() && title_joined.contains(phrase) {
                    lexical_score = lexical_score.saturating_add(35);
                }
                if phrase.len() >= 4 && !peer_joined.is_empty() && peer_joined.contains(phrase) {
                    lexical_score = lexical_score.saturating_add(25);
                }
                matched_tokens = unique_query.len();
                matched_flags.fill(true);
                if best_field != Some("name") {
                    best_field = Some("project");
                }
            } else if query_joined == peer_joined {
                lexical_score = lexical_score.saturating_add(70);
                matched_tokens = unique_query.len();
                matched_flags.fill(true);
                if best_field != Some("name") {
                    best_field = Some("peer");
                }
            } else if query_joined.len() >= 4
                && !title_joined.is_empty()
                && title_joined.contains(&query_joined)
            {
                lexical_score = lexical_score.saturating_add(40);
                if best_field.is_none() {
                    best_field = Some("title");
                }
            } else if allow_tight_direct_fuzzy && matched_tokens == 0 {
                // Tight 1-word fuzzy match against joined multi-word nickname/project/title
                // (e.g. "Voxlub. ..." against project "vox-loop" or title "Vox Loop").
                let mut best_tight_joined: Option<(&'static str, u32)> = None;
                if !nickname_joined.is_empty()
                    && is_tight_direct_fuzzy_match(&query_joined, &nickname_joined)
                {
                    best_tight_joined = Some(("name", 70));
                }
                if !project_is_generic
                    && !project_joined.is_empty()
                    && is_tight_direct_fuzzy_match(&query_joined, &project_joined)
                    && 40 > best_tight_joined.map(|(_, p)| p).unwrap_or(0)
                {
                    best_tight_joined = Some(("project", 40));
                }
                if !title_joined.is_empty()
                    && is_tight_direct_fuzzy_match(&query_joined, &title_joined)
                    && 38 > best_tight_joined.map(|(_, p)| p).unwrap_or(0)
                {
                    best_tight_joined = Some(("title", 38));
                }
                if let Some((field, pts)) = best_tight_joined {
                    lexical_score = lexical_score.saturating_add(pts);
                    matched_tokens = unique_query.len();
                    matched_flags.fill(true);
                    matched_first_token = true;
                    if field == "name" {
                        matched_nickname = true;
                    }
                    max_matched_token_len = max_matched_token_len.max(query_joined.len());
                    if best_field.is_none() || (best_field != Some("name") && pts > best_field_score)
                    {
                        best_field = Some(field);
                    }
                    if matched_terms.is_empty() {
                        matched_terms.push(query_joined.clone());
                    }
                }
            } else if allow_full_fuzzy
                || (fuzzy_mode == FuzzyMode::DirectVocative
                    && unique_query.len() >= 2
                    && !unique_query.iter().any(|qt| is_direct_fuzzy_stopword(qt)))
                || (fuzzy_mode == FuzzyMode::DirectPeriod
                    && unique_query.len() >= 2
                    && query_joined.len() >= 6
                    && !unique_query.iter().any(|qt| is_direct_fuzzy_stopword(qt)))
            {
                let mut best_joined_fuzzy: Option<(&'static str, u32)> = None;
                if !nickname_joined.is_empty() {
                    let nick_fuzzy =
                        joined_phrase_fuzzy_bonus(&query_joined, &nickname_joined, 85, 70);
                    if nick_fuzzy > 0 {
                        best_joined_fuzzy = Some(("name", nick_fuzzy));
                    }
                }
                if !project_is_generic {
                    let proj_fuzzy =
                        joined_phrase_fuzzy_bonus(&query_joined, &project_joined, 75, 65);
                    if proj_fuzzy > best_joined_fuzzy.map(|(_, p)| p).unwrap_or(0) {
                        best_joined_fuzzy = Some(("project", proj_fuzzy));
                    }
                }
                if allow_full_fuzzy
                    || (matches!(
                        fuzzy_mode,
                        FuzzyMode::DirectVocative | FuzzyMode::DirectPeriod
                    ) && unique_query.len() >= 2
                        && query_joined.len() >= 6)
                {
                    let title_fuzzy =
                        joined_phrase_fuzzy_bonus(&query_joined, &title_joined, 65, 55);
                    if title_fuzzy > best_joined_fuzzy.map(|(_, p)| p).unwrap_or(0) {
                        best_joined_fuzzy = Some(("title", title_fuzzy));
                    }
                    // Also check individual title tokens (e.g. "vov loop" -> "voxloop" inside
                    // "VoxLoop Architecture") and contiguous windows matching query length.
                    for tok in &title_tokens {
                        let tok_fuzzy =
                            joined_phrase_fuzzy_bonus(&query_joined, tok, 65, 55);
                        if tok_fuzzy > best_joined_fuzzy.map(|(_, p)| p).unwrap_or(0) {
                            best_joined_fuzzy = Some(("title", tok_fuzzy));
                        }
                    }
                    let win = unique_query.len();
                    if win >= 2 && title_tokens.len() > win {
                        for slice in title_tokens.windows(win) {
                            let win_joined = slice.concat();
                            let win_fuzzy =
                                joined_phrase_fuzzy_bonus(&query_joined, &win_joined, 65, 55);
                            if win_fuzzy > best_joined_fuzzy.map(|(_, p)| p).unwrap_or(0) {
                                best_joined_fuzzy = Some(("title", win_fuzzy));
                            }
                        }
                    }
                }

                if let Some((field, pts)) = best_joined_fuzzy {
                    lexical_score = lexical_score.saturating_add(pts);
                    matched_tokens = unique_query.len();
                    matched_flags.fill(true);
                    matched_first_token = true;
                    if field == "name" {
                        matched_nickname = true;
                    }
                    max_matched_token_len = max_matched_token_len.max(query_joined.len());
                    if best_field.is_none() || (best_field != Some("name") && pts > best_field_score)
                    {
                        best_field = Some(field);
                    }
                    if matched_terms.is_empty() {
                        matched_terms.push(unique_query.join(" "));
                    }
                }
            }
        }

        // Full token coverage bonus when every target token matched the session.
        if matched_tokens == unique_query.len() {
            lexical_score = lexical_score.saturating_add(40);
        }
    }

    let mut bonus_score: u32 = 0;
    if session.listening {
        bonus_score += 12;
    }
    let age_secs = (now - session.last_seen_at).num_seconds().max(0);
    if age_secs <= 300 {
        bonus_score += 8;
    } else if age_secs <= 3600 {
        bonus_score += 5;
    } else if age_secs <= 21_600 {
        bonus_score += 2;
    }

    let total_score = lexical_score.saturating_add(bonus_score);
    let reason = build_reason(
        best_field,
        session.nickname.as_deref(),
        &matched_terms,
        session.listening,
    );

    let matched_query_tokens: Vec<String> = unique_query
        .iter()
        .zip(matched_flags.iter())
        .filter_map(|(&qt, &matched)| matched.then(|| qt.to_string()))
        .collect();

    ScoredCandidate {
        candidate: DispatchCandidate {
            session: session.clone(),
            score: total_score,
            reason,
        },
        lexical_score,
        matched_tokens,
        matched_first_token,
        matched_nickname,
        max_matched_token_len,
        matched_query_tokens,
    }
}

fn match_nickname_score(
    query_token: &str,
    nickname_tokens: &[String],
    fuzzy_policy: FuzzyMatchPolicy,
) -> u32 {
    let mut best = 0;
    for nt in nickname_tokens {
        if nt == query_token {
            return 95;
        }
        match fuzzy_policy {
            FuzzyMatchPolicy::None => {}
            FuzzyMatchPolicy::TightDirect => {
                if is_tight_direct_fuzzy_match(query_token, nt) {
                    best = best.max(70);
                }
            }
            FuzzyMatchPolicy::Full => {
                if nt.len() >= 4
                    && query_token.len() >= 3
                    && !FALLBACK_STOPWORDS.contains(&query_token)
                {
                    let dl_match = damerau_levenshtein(query_token, nt) <= 1;
                    let phonetic_match =
                        query_token.len() >= 4 && is_phonetic_or_edit_match(query_token, nt);
                    if dl_match || phonetic_match {
                        best = best.max(70);
                    }
                }
            }
        }
    }
    best
}

/// Simple English singular/plural equivalence for tokens with base length >= 4
/// (e.g. "dashboard" <-> "dashboards", "report" <-> "reports", "branch" <-> "branches",
/// "story" <-> "stories").
fn is_simple_plural_equivalent(a: &str, b: &str) -> bool {
    let (shorter, longer) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if shorter.len() < 4 {
        return false;
    }
    if let Some(stem) = longer.strip_suffix('s')
        && stem == shorter
    {
        return true;
    }
    if let Some(stem) = longer.strip_suffix("es")
        && stem == shorter
        && (shorter.ends_with('s')
            || shorter.ends_with('x')
            || shorter.ends_with('z')
            || shorter.ends_with("ch")
            || shorter.ends_with("sh"))
    {
        return true;
    }
    if let Some(y_stem) = shorter.strip_suffix('y')
        && let Some(ies_stem) = longer.strip_suffix("ies")
        && y_stem == ies_stem
        && y_stem.len() >= 3
    {
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn match_field_score(
    query_token: &str,
    field_tokens: &[String],
    exact_pts: u32,
    prefix_pts: u32,
    fuzzy_pts: u32,
    substr_pts: u32,
    fuzzy_policy: FuzzyMatchPolicy,
    restrict_generic_tokens: bool,
) -> u32 {
    let mut best = 0;
    let qlen = query_token.len();
    for ft in field_tokens {
        let generic_tok = restrict_generic_tokens && is_generic_project_name(ft);
        if ft == query_token {
            if generic_tok && fuzzy_policy != FuzzyMatchPolicy::Full {
                continue;
            }
            return exact_pts;
        }
        if generic_tok {
            continue;
        }
        if is_simple_plural_equivalent(query_token, ft) {
            return exact_pts;
        }
        let flen = ft.len();
        let min_len = qlen.min(flen);
        let max_len = qlen.max(flen);

        // Tightened prefix matching: require token length >= 4 AND >= 75% length ratio
        // so "web" never hijacks "website" and "ev" never matches longer words.
        if qlen >= 4
            && flen >= 4
            && min_len * 4 >= max_len * 3
            && (ft.starts_with(query_token) || query_token.starts_with(ft.as_str()))
        {
            best = best.max(prefix_pts);
            continue;
        }

        // Long compound suffix/substring match (e.g. "gravity" -> "antigravity").
        if substr_pts > 0
            && qlen >= 6
            && flen >= 6
            && min_len * 2 >= max_len
            && (ft.ends_with(query_token)
                || ft.starts_with(query_token)
                || query_token.ends_with(ft.as_str()))
        {
            best = best.max(substr_pts);
            continue;
        }

        // Phonetic + Damerau-Levenshtein fuzzy match inside explicit/direct address clauses.
        if fuzzy_pts > 0 {
            let fuzzy_matched = match fuzzy_policy {
                FuzzyMatchPolicy::None => false,
                FuzzyMatchPolicy::TightDirect => is_tight_direct_fuzzy_match(query_token, ft),
                FuzzyMatchPolicy::Full => {
                    !FALLBACK_STOPWORDS.contains(&query_token)
                        && is_phonetic_or_edit_match(query_token, ft)
                }
            };
            if fuzzy_matched {
                best = best.max(fuzzy_pts);
            }
        }
    }
    best
}

fn build_reason(
    best_field: Option<&'static str>,
    nickname: Option<&str>,
    matched_terms: &[String],
    listening: bool,
) -> String {
    let mut parts = Vec::new();
    match (best_field, matched_terms.is_empty()) {
        (Some("name"), false) => {
            let display = nickname
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| matched_terms.join(", "));
            parts.push(format!("name match ({display})"));
        }
        (Some(field), false) => {
            parts.push(format!("{field} match ({})", matched_terms.join(", ")));
        }
        _ => parts.push("fallback candidate".to_string()),
    }
    if listening {
        parts.push("listening".to_string());
    }
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;
    use voxloop_core::SessionSource;

    fn sample_sessions(now: DateTime<Utc>) -> Vec<RoutableSession> {
        vec![
            RoutableSession {
                id: "voxloop:agy-voxloop-c658".to_string(),
                peer: "agy-voxloop-c658".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "voxloop".to_string(),
                title: Some("VoxLoop Architecture".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(1),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:claude-mobile-designer-fcc3".to_string(),
                peer: "claude-mobile-designer-fcc3".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "mobile-designer".to_string(),
                title: Some("Mobile designer 3D".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(2),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:agy-ops-3337".to_string(),
                peer: "agy-ops-3337".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "ops-dashboard".to_string(),
                title: Some("OPS dashboard & Dev".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(5),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:opencode-billing-11aa".to_string(),
                peer: "opencode-billing-11aa".to_string(),
                harness: HarnessKind::Opencode,
                host: "build-node".to_string(),
                project: "billing-api".to_string(),
                title: Some("Invoice webhook retries".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: false,
                last_seen_at: now - ChronoDuration::hours(2),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:hermes-analytics-99bb".to_string(),
                peer: "hermes-analytics-99bb".to_string(),
                harness: HarnessKind::Hermes,
                host: "analytics-host".to_string(),
                project: "analytics".to_string(),
                title: Some("Daily metrics rollup".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(10),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:claude-docs-77cc".to_string(),
                peer: "claude-docs-77cc".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "docs-site".to_string(),
                title: Some("API guide".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: false,
                last_seen_at: now - ChronoDuration::hours(5),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
        ]
    }

    fn audit_sessions(now: DateTime<Utc>) -> Vec<RoutableSession> {
        vec![
            RoutableSession {
                id: "voxloop:agy-voxloop-c658".to_string(),
                peer: "agy-voxloop-c658".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "voxloop".to_string(),
                title: Some("VoxLoop".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(1),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:agy-main-ws".to_string(),
                peer: "agy-main-ws".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "workspace".to_string(),
                title: Some("Main Antigravity".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(2),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:claude-main-ws".to_string(),
                peer: "claude-main-ws".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "workspace".to_string(),
                title: Some("Main Claude".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(1),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:agy-ops-3337".to_string(),
                peer: "agy-ops-3337".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "ops-dashboard".to_string(),
                title: Some("OPS Dashboard & Dev".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(3),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "voxloop:claude-theme-88dd".to_string(),
                peer: "claude-theme-88dd".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "mobile-website".to_string(),
                title: Some("Mobile Website & Theme Plan".to_string()),
                nickname: None,
                source: SessionSource::Voxloop,
                listening: true,
                last_seen_at: now - ChronoDuration::minutes(4),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
        ]
    }

    #[test]
    fn matches_direct_project_address_and_cleans_body() {
        let now = Utc::now();
        let sessions = sample_sessions(now);
        let resp = match_dispatch_at("VoxLoop, add a retry button", &sessions, now);

        let matched = resp.matched.expect("expected voxloop match");
        assert_eq!(matched.session.peer, "agy-voxloop-c658");
        assert_eq!(resp.address_phrase.as_deref(), Some("VoxLoop"));
        assert_eq!(resp.cleaned_body, "add a retry button");
        assert!(resp.explicit_address);
        assert_eq!(resp.routed_by.as_deref(), Some("rules"));
        assert_eq!(resp.candidates.len(), MAX_CANDIDATES);
        assert_eq!(resp.candidates[0].session.peer, "agy-voxloop-c658");
    }

    #[test]
    fn matches_explicit_send_lead_in_and_strips_filler_words() {
        let now = Utc::now();
        let sessions = sample_sessions(now);
        let resp = match_dispatch_at(
            "Send this to the mobile designer session: fix header padding",
            &sessions,
            now,
        );

        let matched = resp.matched.expect("expected mobile-designer match");
        assert_eq!(matched.session.peer, "claude-mobile-designer-fcc3");
        assert_eq!(
            resp.address_phrase.as_deref(),
            Some("the mobile designer session")
        );
        assert_eq!(resp.cleaned_body, "fix header padding");
        assert!(resp.explicit_address);
        assert_eq!(resp.routed_by.as_deref(), Some("rules"));
    }

    #[test]
    fn matches_tell_connector_lead_in() {
        let now = Utc::now();
        let sessions = sample_sessions(now);
        let resp = match_dispatch_at("Tell ops to check staging logs", &sessions, now);

        let matched = resp.matched.expect("expected ops match");
        assert_eq!(matched.session.peer, "agy-ops-3337");
        assert_eq!(resp.address_phrase.as_deref(), Some("ops"));
        assert_eq!(resp.cleaned_body, "check staging logs");
        assert!(resp.explicit_address);
    }

    #[test]
    fn matches_ask_and_hey_lead_ins() {
        let now = Utc::now();
        let sessions = sample_sessions(now);

        let ask_resp = match_dispatch_at("Ask billing if webhook retries passed", &sessions, now);
        assert_eq!(
            ask_resp.matched.as_ref().unwrap().session.peer,
            "opencode-billing-11aa"
        );
        assert_eq!(ask_resp.cleaned_body, "if webhook retries passed");
        assert!(ask_resp.explicit_address);

        let hey_resp = match_dispatch_at("Hey analytics, refresh the daily chart", &sessions, now);
        assert_eq!(
            hey_resp.matched.as_ref().unwrap().session.peer,
            "hermes-analytics-99bb"
        );
        assert_eq!(hey_resp.cleaned_body, "refresh the daily chart");
        assert!(hey_resp.explicit_address);
    }

    #[test]
    fn falls_back_without_losing_text_when_no_target_matches() {
        let now = Utc::now();
        let sessions = sample_sessions(now);
        let transcript = "Restart the background worker and inspect memory usage";
        let resp = match_dispatch_at(transcript, &sessions, now);

        assert!(resp.matched.is_none());
        assert!(resp.address_phrase.is_none());
        assert!(!resp.explicit_address);
        assert_eq!(resp.routed_by.as_deref(), Some("none"));
        assert_eq!(resp.cleaned_body, transcript);
        assert_eq!(resp.candidates.len(), MAX_CANDIDATES);
        assert!(resp.candidates[0].session.listening);
    }

    #[test]
    fn matches_opening_compound_phrase_when_leading_filler_has_comma() {
        let now = Utc::now();
        let sessions = sample_sessions(now);
        let transcript = "Actually, check the mobile designer build logs";
        let resp = match_dispatch_at(transcript, &sessions, now);

        let matched = resp.matched.expect("expected opening clause match");
        assert_eq!(matched.session.peer, "claude-mobile-designer-fcc3");
        assert!(resp.address_phrase.is_none());
        assert_eq!(resp.cleaned_body, transcript);
    }

    #[test]
    fn prefers_opening_addressee_with_stt_aliases_over_later_body_mentions() {
        let now = Utc::now();
        let mut sessions = sample_sessions(now);
        sessions.push(RoutableSession {
            id: "voxloop:agy-main-55e5".to_string(),
            peer: "agy-main-55e5".to_string(),
            harness: HarnessKind::Agy,
            host: "workstation".to_string(),
            project: "workspace".to_string(),
            title: Some("Main Antigravity (workstation)".to_string()),
            nickname: None,
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        });

        let transcript =
            "Main anti-gravity yeah please check with voxloop session how presets work";
        let resp = match_dispatch_at(transcript, &sessions, now);
        assert_eq!(
            resp.matched
                .as_ref()
                .expect("expected Main Antigravity match")
                .session
                .peer,
            "agy-main-55e5"
        );
        assert!(resp.explicit_address);

        let agi_resp = match_dispatch_at("Main AGI, check the build logs", &sessions, now);
        assert_eq!(
            agi_resp
                .matched
                .as_ref()
                .expect("expected AGI alias match")
                .session
                .peer,
            "agy-main-55e5"
        );
        assert!(agi_resp.explicit_address);
    }

    #[test]
    fn handles_stt_phonetic_corruptions_and_lead_ins() {
        let now = Utc::now();
        let sessions = audit_sessions(now);

        let box_loop = match_dispatch_at("Yo box loop, send me a test", &sessions, now);
        assert_eq!(
            box_loop.matched.as_ref().expect("expected VoxLoop").session.peer,
            "agy-voxloop-c658"
        );
        assert!(box_loop.explicit_address);
        assert_eq!(box_loop.routed_by.as_deref(), Some("rules"));
        assert_eq!(box_loop.cleaned_body, "send me a test");

        let fox_loop = match_dispatch_at("Fox loop, send me a test", &sessions, now);
        assert_eq!(
            fox_loop.matched.as_ref().expect("expected VoxLoop").session.peer,
            "agy-voxloop-c658"
        );
        assert!(fox_loop.explicit_address);
        assert_eq!(fox_loop.cleaned_body, "send me a test");

        for phrase in [
            "Main antagonity, check the logs",
            "Main ante gravity, check the logs",
            "Main gravity, check the logs",
        ] {
            let resp = match_dispatch_at(phrase, &sessions, now);
            assert_eq!(
                resp.matched
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected Main Antigravity for '{phrase}'"))
                    .session
                    .peer,
                "agy-main-ws",
                "wrong session for '{phrase}'"
            );
            assert!(resp.explicit_address, "expected explicit_address for '{phrase}'");
            assert_eq!(resp.cleaned_body, "check the logs");
        }

        for phrase in [
            "Main claw, send me the links",
            "Main clot, send me the links",
            "Main cloud, send me the links",
            "Main class, send me the links",
        ] {
            let resp = match_dispatch_at(phrase, &sessions, now);
            assert_eq!(
                resp.matched
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected Main Claude for '{phrase}'"))
                    .session
                    .peer,
                "claude-main-ws",
                "wrong session for '{phrase}'"
            );
            assert!(resp.explicit_address, "expected explicit_address for '{phrase}'");
            assert_eq!(resp.cleaned_body, "send me the links");
        }
    }

    #[test]
    fn handles_spoken_self_correction_and_avoids_main_coin_flip() {
        let now = Utc::now();
        let sessions = audit_sessions(now);

        let corrected = match_dispatch_at("Main no wait, voxloop. Can you help?", &sessions, now);
        assert_eq!(
            corrected
                .matched
                .as_ref()
                .expect("expected VoxLoop after self-correction")
                .session
                .peer,
            "agy-voxloop-c658"
        );
        assert!(corrected.explicit_address);
        assert_eq!(corrected.address_phrase.as_deref(), Some("voxloop"));
        assert_eq!(corrected.cleaned_body, "Can you help?");

        // Ambiguous "Main <unknown>" when both Main Antigravity and Main Claude exist
        // must NOT silently coin-flip between them.
        let ambiguous = match_dispatch_at("Main banana, check the logs", &sessions, now);
        assert!(
            ambiguous.matched.is_none(),
            "expected ambiguous tie instead of coin-flip, got: {:?}",
            ambiguous.matched
        );
        assert!(!ambiguous.explicit_address);
        assert_eq!(ambiguous.routed_by.as_deref(), Some("none"));
    }

    #[test]
    fn discourse_actually_or_sorry_after_vocative_does_not_hijack_to_body_session() {
        let now = Utc::now();
        let mut sessions = audit_sessions(now);
        sessions.push(RoutableSession {
            id: "voxloop:agy-scotty-55e5".to_string(),
            peer: "agy-scotty-55e5".to_string(),
            harness: HarnessKind::Agy,
            host: "workstation".to_string(),
            project: "infra".to_string(),
            title: Some("Main Antigravity / Scotty".to_string()),
            nickname: Some("Scotty".to_string()),
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        });
        sessions.push(RoutableSession {
            id: "voxloop:agy-rpg-c11d".to_string(),
            peer: "agy-rpg-c11d".to_string(),
            harness: HarnessKind::Agy,
            host: "worker".to_string(),
            project: "rpg".to_string(),
            title: Some("Three.js Audit And Chat Analysis".to_string()),
            nickname: None,
            source: SessionSource::Voxloop,
            listening: false,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        });

        for transcript in [
            "Scotty, actually, I think you started the Three.js session on worker. You started it remotely through Tmux, so you should be able to contact it that way.",
            "Scotty, actually, can you check the Three.js session?",
            "Scotty, actually, Three.js is stuck on worker.",
            "Scotty, sorry, I broke the Three.js session earlier.",
        ] {
            let resp = match_dispatch_at(transcript, &sessions, now);
            assert_eq!(
                resp.matched
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected Scotty for '{transcript}'"))
                    .session
                    .peer,
                "agy-scotty-55e5",
                "misrouted '{transcript}'"
            );
            assert!(resp.explicit_address);
        }

        // Unaddressed body mention mid-sentence must NOT trigger an implicit hijack.
        let unaddressed = match_dispatch_at(
            "I think you started the Three.js session on worker.",
            &sessions,
            now,
        );
        assert!(
            unaddressed.matched.is_none(),
            "expected no implicit hijack on mid-sentence body mention, got: {:?}",
            unaddressed.matched
        );
        assert!(!unaddressed.explicit_address);

        // Explicit self-correction after "actually" still redirects when a new addressee leads.
        let explicit_redirect =
            match_dispatch_at("Scotty, actually VoxLoop, check this log", &sessions, now);
        assert_eq!(
            explicit_redirect
                .matched
                .as_ref()
                .expect("expected VoxLoop redirect")
                .session
                .peer,
            "agy-voxloop-c658"
        );
        assert!(explicit_redirect.explicit_address);
    }

    #[test]
    fn opening_word_addressee_is_not_tied_or_outranked_by_later_body_word_match() {
        let now = Utc::now();
        let sessions = audit_sessions(now);
        // Unpunctuated opening "VoxLoop ..." contains the word "agents" later in the sentence,
        // which matches "Agent Bus Implementation" at token index > 0. Word 0 ("VoxLoop") must win
        // cleanly as explicit_address=true rather than tying with "Agent Bus".
        let transcript = "VoxLoop I just had an idea it would be nice if agents can send me images so if they can attach an image or a file like PDF";
        let resp = match_dispatch_at_with_fallback(
            transcript,
            &sessions,
            now,
            None,
            Some("agy-main-ws"),
            Some(20),
        );
        assert_eq!(
            resp.matched
                .as_ref()
                .expect("expected VoxLoop match")
                .session
                .peer,
            "agy-voxloop-c658"
        );
        assert!(resp.explicit_address);
        assert_eq!(resp.routed_by.as_deref(), Some("rules"));
    }

    #[test]
    fn eliminates_false_positive_body_and_prefix_hijacks() {
        let now = Utc::now();
        let sessions = audit_sessions(now);

        for transcript in [
            "I'm getting them in the web app",
            "Yes, EV dev seems to work now",
            "Maybe add dictionaries for Antagravity",
        ] {
            let resp = match_dispatch_at(transcript, &sessions, now);
            assert!(
                resp.matched.is_none(),
                "expected NO hijack for '{transcript}', got: {:?}",
                resp.matched
            );
            assert!(
                !resp.explicit_address,
                "expected explicit_address=false for '{transcript}'"
            );
            assert_eq!(resp.routed_by.as_deref(), Some("none"));
            assert_eq!(resp.cleaned_body, transcript);
        }
    }

    #[test]
    fn falls_back_to_default_target_when_unaddressed_but_preserves_explicit_address() {
        let now = Utc::now();
        let mut sessions = sample_sessions(now);
        sessions.push(RoutableSession {
            id: "voxloop:agy-infra-cluster-55e5".to_string(),
            peer: "agy-infra-cluster-55e5".to_string(),
            harness: HarnessKind::Agy,
            host: "workstation".to_string(),
            project: "infra-cluster".to_string(),
            title: Some("Main Antigravity".to_string()),
            nickname: None,
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        });

        let unaddressed = "Check why the staging build failed";
        let fallback_resp = match_dispatch_at_with_fallback(
            unaddressed,
            &sessions,
            now,
            Some("Main Antigravity"),
            None,
            None,
        );
        let matched = fallback_resp
            .matched
            .expect("expected fallback match to Main Antigravity");
        assert_eq!(matched.session.peer, "agy-infra-cluster-55e5");
        assert_eq!(matched.reason, "default session (Main Antigravity)");
        assert!(fallback_resp.address_phrase.is_none());
        assert!(!fallback_resp.explicit_address);
        assert_eq!(fallback_resp.routed_by.as_deref(), Some("default"));
        assert_eq!(fallback_resp.cleaned_body, unaddressed);
        assert_eq!(fallback_resp.candidates[0].session.peer, "agy-infra-cluster-55e5");
        assert_eq!(
            fallback_resp
                .candidates
                .iter()
                .filter(|c| c.session.peer == "agy-infra-cluster-55e5")
                .count(),
            1,
            "default candidate must be deduplicated"
        );

        let addressed_resp = match_dispatch_at_with_fallback(
            "VoxLoop, add a retry button",
            &sessions,
            now,
            Some("Main Antigravity"),
            None,
            None,
        );
        let addressed_matched = addressed_resp
            .matched
            .expect("expected explicit VoxLoop match");
        assert_eq!(addressed_matched.session.peer, "agy-voxloop-c658");
        assert_eq!(addressed_resp.address_phrase.as_deref(), Some("VoxLoop"));
        assert!(addressed_resp.explicit_address);
        assert_eq!(addressed_resp.routed_by.as_deref(), Some("rules"));
        assert_eq!(addressed_resp.cleaned_body, "add a retry button");

        // Exact case-insensitive peer match works as default target too.
        let exact_peer_resp = match_dispatch_at_with_fallback(
            unaddressed,
            &sessions,
            now,
            Some("AGY-INFRA-CLUSTER-55E5"),
            None,
            None,
        );
        assert_eq!(
            exact_peer_resp
                .matched
                .as_ref()
                .expect("expected exact peer default match")
                .session
                .peer,
            "agy-infra-cluster-55e5"
        );
        assert_eq!(
            exact_peer_resp.matched.unwrap().reason,
            "default session (AGY-INFRA-CLUSTER-55E5)"
        );
        assert!(!exact_peer_resp.explicit_address);
        assert_eq!(exact_peer_resp.routed_by.as_deref(), Some("default"));

        // Non-matching default target leaves matched as None.
        let no_match_resp = match_dispatch_at_with_fallback(
            unaddressed,
            &sessions,
            now,
            Some("Nonexistent Workspace"),
            None,
            None,
        );
        assert!(no_match_resp.matched.is_none());
        assert!(!no_match_resp.explicit_address);
        assert_eq!(no_match_resp.routed_by.as_deref(), Some("none"));
    }

    #[test]
    fn recent_active_notify_peer_beats_default_target_within_60s() {
        let now = Utc::now();
        let mut sessions = audit_sessions(now);
        sessions.push(RoutableSession {
            id: "agent-bus:agy-config-8d03".to_string(),
            peer: "agy-config-8d03".to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "config".to_string(),
            title: Some("Config".to_string()),
            nickname: None,
            source: SessionSource::AgentBus,
            listening: true,
            last_seen_at: now - ChronoDuration::seconds(10),
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        });

        let transcript = "Yes, go ahead and apply it";

        // 22s-old active_notify_peer beats default_dispatch_target ("Main Antigravity")
        let recent = match_dispatch_at_with_fallback(
            transcript,
            &sessions,
            now,
            Some("Main Antigravity"),
            Some("agy-config-8d03"),
            Some(22),
        );
        let matched = recent
            .matched
            .expect("expected recent active_notify_peer to win over default target");
        assert_eq!(matched.session.peer, "agy-config-8d03");
        assert_eq!(matched.reason, "recent notification (22s ago)");
        assert!(matched.score > 210);
        assert!(!recent.explicit_address);
        assert_eq!(recent.routed_by.as_deref(), Some("active_notify"));
        assert_eq!(recent.cleaned_body, transcript);
        assert_eq!(recent.candidates[0].session.peer, "agy-config-8d03");
        assert_eq!(
            recent
                .candidates
                .iter()
                .filter(|c| c.session.peer == "agy-config-8d03")
                .count(),
            1
        );

        // Inclusive 60s boundary still routes to active_notify_peer
        let at_60 = match_dispatch_at_with_fallback(
            transcript,
            &sessions,
            now,
            Some("Main Antigravity"),
            Some("agy-config-8d03"),
            Some(60),
        );
        assert_eq!(
            at_60.matched.as_ref().unwrap().session.peer,
            "agy-config-8d03"
        );
        assert_eq!(at_60.routed_by.as_deref(), Some("active_notify"));

        // Expired (>60s) falls through to default_dispatch_target
        let expired = match_dispatch_at_with_fallback(
            transcript,
            &sessions,
            now,
            Some("Main Antigravity"),
            Some("agy-config-8d03"),
            Some(61),
        );
        assert_eq!(
            expired.matched.as_ref().unwrap().session.peer,
            "agy-main-ws"
        );
        assert!(!expired.explicit_address);
        assert_eq!(expired.routed_by.as_deref(), Some("default"));

        // Disconnected active_notify_peer not in sessions falls through to default_dispatch_target
        let missing_peer = match_dispatch_at_with_fallback(
            transcript,
            &sessions,
            now,
            Some("Main Antigravity"),
            Some("agy-gone-9999"),
            Some(10),
        );
        assert_eq!(
            missing_peer.matched.as_ref().unwrap().session.peer,
            "agy-main-ws"
        );
        assert_eq!(missing_peer.routed_by.as_deref(), Some("default"));

        // Explicit address still overrides active_notify_peer even within 60s
        let explicit = match_dispatch_at_with_fallback(
            "VoxLoop, add a retry button",
            &sessions,
            now,
            Some("Main Antigravity"),
            Some("agy-config-8d03"),
            Some(10),
        );
        assert_eq!(
            explicit.matched.as_ref().unwrap().session.peer,
            "agy-voxloop-c658"
        );
        assert!(explicit.explicit_address);
        assert_eq!(explicit.routed_by.as_deref(), Some("rules"));
        assert_eq!(explicit.cleaned_body, "add a retry button");
    }

    #[test]
    fn baseline_ties_and_absent_default_return_none_while_sole_listening_session_matches() {
        let now = Utc::now();
        let agy_sessions = vec![
            RoutableSession {
                id: "agent-bus:agy-scratch-4ad1".to_string(),
                peer: "agy-scratch-4ad1".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "scratch".to_string(),
                title: None,
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(5),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:agy-config-8d03".to_string(),
                peer: "agy-config-8d03".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "config".to_string(),
                title: None,
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(5),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:agy-voxloop-c658".to_string(),
                peer: "agy-voxloop-c658".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "voxloop".to_string(),
                title: Some("VoxLoop".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(5),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
        ];

        let transcript = "Thank you very much";

        // 1. No default target + multiple listening sessions tied at baseline score 20 -> None
        let tie_no_default =
            match_dispatch_at_with_fallback(transcript, &agy_sessions, now, None, None, None);
        assert!(
            tie_no_default.matched.is_none(),
            "must never silently pick an arbitrary score-20 tie session, got: {:?}",
            tie_no_default.matched
        );
        assert!(!tie_no_default.explicit_address);
        assert_eq!(tie_no_default.routed_by.as_deref(), Some("none"));
        assert!(
            tie_no_default
                .candidates
                .iter()
                .all(|c| c.score == 20 && c.reason.contains("No session named"))
        );

        // 2. Configured default ("Main Antigravity") temporarily absent during restart ->
        //    must NOT hijack another `agy-*` session via partial "antigravity" harness match!
        let absent_title_default = match_dispatch_at_with_fallback(
            transcript,
            &agy_sessions,
            now,
            Some("Main Antigravity"),
            None,
            None,
        );
        assert!(
            absent_title_default.matched.is_none(),
            "absent default must not route to unrelated agy session, got: {:?}",
            absent_title_default.matched
        );
        assert_eq!(absent_title_default.routed_by.as_deref(), Some("none"));

        // 3. Configured default by peer ID ("agy-main-ws") temporarily absent ->
        //    must NOT hijack another `agy-*` session via partial "agy" peer token!
        let absent_peer_default = match_dispatch_at_with_fallback(
            transcript,
            &agy_sessions,
            now,
            Some("agy-main-ws"),
            None,
            None,
        );
        assert!(
            absent_peer_default.matched.is_none(),
            "absent peer default must not route to unrelated agy session, got: {:?}",
            absent_peer_default.matched
        );
        assert_eq!(absent_peer_default.routed_by.as_deref(), Some("none"));

        // 4. Even with only 1 other `agy-*` session + 1 `claude-*` session, absent
        //    "Main Antigravity" must NOT partially match the lone unrelated `agy-*` session!
        let mixed_pair = vec![
            agy_sessions[0].clone(),
            RoutableSession {
                id: "agent-bus:claude-docs-77cc".to_string(),
                peer: "claude-docs-77cc".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "docs".to_string(),
                title: Some("Docs".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(5),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
        ];
        let partial_mismatch = match_dispatch_at_with_fallback(
            transcript,
            &mixed_pair,
            now,
            Some("Main Antigravity"),
            None,
            None,
        );
        assert!(
            partial_mismatch.matched.is_none(),
            "partial harness match for absent default must not route, got: {:?}",
            partial_mismatch.matched
        );

        // 5. Single listening session convenience when sessions.len() == 1
        let sole_listening = vec![agy_sessions[2].clone()];
        let sole_resp =
            match_dispatch_at_with_fallback(transcript, &sole_listening, now, None, None, None);
        let sole_matched = sole_resp
            .matched
            .expect("expected sole listening session to match");
        assert_eq!(sole_matched.session.peer, "agy-voxloop-c658");
        assert_eq!(sole_matched.reason, "sole listening session");
        assert!(!sole_resp.explicit_address);
        assert_eq!(sole_resp.routed_by.as_deref(), Some("sole_session"));

        // 6. Single NON-listening session must NOT auto-route
        let mut sole_idle = agy_sessions[2].clone();
        sole_idle.listening = false;
        let idle_resp =
            match_dispatch_at_with_fallback(transcript, &[sole_idle], now, None, None, None);
        assert!(idle_resp.matched.is_none());
        assert_eq!(idle_resp.routed_by.as_deref(), Some("none"));
    }

    #[test]
    fn matches_friendly_nickname_at_highest_priority_while_preserving_title_routing() {
        let now = Utc::now();
        let mut sessions = audit_sessions(now);
        sessions[0].nickname = Some("Alex".to_string());
        sessions[1].nickname = Some("Owen".to_string());
        sessions[2].nickname = Some("Liam".to_string());
        sessions[3].nickname = Some("Maya".to_string());
        sessions[4].nickname = Some("Nora".to_string());

        // Exact nickname match via "Hey Maya, ..."
        let resp = match_dispatch_at("Hey Maya, check the migration", &sessions, now);
        let matched = resp.matched.expect("expected Maya match");
        assert_eq!(matched.session.peer, "agy-ops-3337");
        assert!(resp.explicit_address);
        assert_eq!(resp.cleaned_body, "check the migration");
        assert!(
            matched.reason.starts_with("name match (Maya)"),
            "unexpected reason: {}",
            matched.reason
        );

        // Phonetic / DL<=1 match on >= 4-char nickname in opening phrase
        let fuzzy = match_dispatch_at("Hey Maia, check the migration", &sessions, now);
        let fuzzy_matched = fuzzy.matched.expect("expected fuzzy Maya match");
        assert_eq!(fuzzy_matched.session.peer, "agy-ops-3337");
        assert!(fuzzy.explicit_address);
        assert!(
            fuzzy_matched.reason.starts_with("name match (Maya)"),
            "unexpected fuzzy reason: {}",
            fuzzy_matched.reason
        );

        // Unpunctuated opening exact nickname match
        let unpunct = match_dispatch_at("Hey Maya check the migration", &sessions, now);
        let unpunct_matched = unpunct.matched.expect("expected unpunctuated Maya match");
        assert_eq!(unpunct_matched.session.peer, "agy-ops-3337");
        assert!(unpunct.explicit_address);

        // Title routing ("Main Claude, ...") still works alongside nicknames
        let title_resp = match_dispatch_at("Main Claude, check the logs", &sessions, now);
        let title_matched = title_resp.matched.expect("expected Main Claude title match");
        assert_eq!(title_matched.session.peer, "claude-main-ws");
        assert!(title_resp.explicit_address);
        assert_eq!(title_resp.cleaned_body, "check the logs");

        // Unaddressed imperative starting with "Open" must NOT hijack to "Owen"
        let no_hijack = match_dispatch_at("Open the dashboard", &sessions, now);
        assert!(
            no_hijack.matched.is_none(),
            "expected no false hijack to Owen, got: {:?}",
            no_hijack.matched
        );
    }

    #[test]
    fn prevents_contraction_and_everyday_opener_phonetic_hijacks() {
        let now = Utc::now();
        let sessions = vec![
            RoutableSession {
                id: "agent-bus:agy-scratch-4ad1".to_string(),
                peer: "agy-scratch-4ad1".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "scratch".to_string(),
                title: Some("AI Order Create & Edit Tools Review".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(10),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:agy-scratch-c658".to_string(),
                peer: "agy-scratch-c658".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "scratch".to_string(),
                title: Some("VoxLoop Latency Debug".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(5),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:claude-main-ws".to_string(),
                peer: "claude-main-ws".to_string(),
                harness: HarnessKind::Claude,
                host: "dev-box".to_string(),
                project: "workspace".to_string(),
                title: Some("Main Claude".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(15),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
            RoutableSession {
                id: "agent-bus:agy-titles-99cc".to_string(),
                peer: "agy-titles-99cc".to_string(),
                harness: HarnessKind::Agy,
                host: "dev-box".to_string(),
                project: "catalog".to_string(),
                title: Some("Product Titles & Labels Check".to_string()),
                nickname: None,
                source: SessionSource::AgentBus,
                listening: true,
                last_seen_at: now - ChronoDuration::seconds(20),
                last_interaction_at: None,
                last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
            },
        ];

        // Contractions must stay merged instead of splitting into orphan "s"/"t" tokens.
        assert_eq!(tokenize("Oh, that's great."), vec!["oh", "thats", "great"]);
        assert_eq!(tokenize("Don't let's go, I'm here"), vec!["dont", "lets", "go", "im", "here"]);

        // 1. Exact reproduction of the "Oh, that's great." phonetic hijack bug:
        //    must NOT match agy-scratch-4ad1 as explicit_address and MUST respect active_notify_peer.
        let repro = "Oh, that's great. That's really nice. Can you debug the delay?";
        let stage1 = match_dispatch_at(repro, &sessions, now);
        assert!(
            stage1.matched.is_none() && !stage1.explicit_address,
            "expected no Stage-1 hijack for '{repro}', got: {:?}",
            stage1.matched
        );
        let fallback = match_dispatch_at_with_fallback(
            repro,
            &sessions,
            now,
            Some("Main Claude"),
            Some("agy-scratch-c658"),
            Some(12),
        );
        assert_eq!(
            fallback.matched.as_ref().expect("expected active_notify fallback").session.peer,
            "agy-scratch-c658"
        );
        assert!(!fallback.explicit_address);
        assert_eq!(fallback.routed_by.as_deref(), Some("active_notify"));

        // 2. Everyday punctuation-split openers (both period and comma variants) must NOT hijack.
        for opener in [
            "Oh, that's great, can you debug the delay?",
            "Totally. Let's do it.",
            "Totally, let's do it.",
            "Deal. Let's ship it.",
            "Deal, let's ship it.",
            "Gotcha. Sounds good.",
            "Gotcha, sounds good.",
            "Details. Can you check?",
            "Scratch. Let's test this.",
            "Hey sgreat, check the build.",
        ] {
            let resp = match_dispatch_at(opener, &sessions, now);
            assert!(
                resp.matched.is_none() && !resp.explicit_address,
                "everyday opener '{opener}' must not hijack, got: {:?}",
                resp.matched
            );
        }

        // 3. Genuine explicit addressing still routes cleanly with explicit_address = true.
        let hey_vox = match_dispatch_at("Hey VoxLoop, check this", &sessions, now);
        assert_eq!(
            hey_vox.matched.as_ref().expect("expected VoxLoop").session.peer,
            "agy-scratch-c658"
        );
        assert!(hey_vox.explicit_address);
        assert_eq!(hey_vox.cleaned_body, "check this");

        let claude_main = match_dispatch_at("Claude main, what's the status?", &sessions, now);
        assert_eq!(
            claude_main.matched.as_ref().expect("expected Main Claude").session.peer,
            "claude-main-ws"
        );
        assert!(claude_main.explicit_address);
        assert_eq!(claude_main.cleaned_body, "what's the status?");

        let direct_vox = match_dispatch_at("VoxLoop, hello", &sessions, now);
        assert_eq!(
            direct_vox.matched.as_ref().expect("expected VoxLoop").session.peer,
            "agy-scratch-c658"
        );
        assert!(direct_vox.explicit_address);
        assert_eq!(direct_vox.cleaned_body, "hello");
    }

    #[test]
    fn disambiguates_sibling_sessions_in_same_project_by_title_and_peer() {
        let now = Utc::now();
        let make = |peer: &str, harness: HarnessKind, project: &str, title: &str| RoutableSession {
            id: format!("agent-bus:{peer}"),
            peer: peer.to_string(),
            harness,
            host: "dev-box".to_string(),
            project: project.to_string(),
            title: Some(title.to_string()),
            nickname: None,
            source: SessionSource::AgentBus,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let sessions = vec![
            make(
                "claude-mobile-designer",
                HarnessKind::Claude,
                "mobile-designer",
                "Mobile designer 3D",
            ),
            make(
                "claude-designer-magento",
                HarnessKind::Claude,
                "mobile-designer",
                "Designer Magento integration",
            ),
            make(
                "claude-designer-review",
                HarnessKind::Claude,
                "mobile-designer",
                "Designer code maturity review",
            ),
            make("agy-scratch-c658", HarnessKind::Agy, "scratch", "VoxLoop"),
        ];

        let resp = match_dispatch_at_with_fallback(
            "Mobile designer. Can you check Firefox performance?",
            &sessions,
            now,
            None,
            Some("agy-scratch-c658"),
            Some(15),
        );
        assert_eq!(
            resp.matched.as_ref().expect("expected claude-mobile-designer").session.peer,
            "claude-mobile-designer"
        );
        assert!(resp.explicit_address);
        assert_eq!(resp.cleaned_body, "Can you check Firefox performance?");
    }

    #[test]
    fn matches_multi_word_vocative_title_with_stt_truncation() {
        let now = Utc::now();
        let make = |peer: &str, title: &str| RoutableSession {
            id: format!("agent-bus:{peer}"),
            peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "workspace".to_string(),
            title: Some(title.to_string()),
            nickname: None,
            source: SessionSource::AgentBus,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let sessions = vec![
            make("agy-growth-9419", "Growth Dashboard"),
            make("agy-ops-3337", "OPS dashboard & Dev"),
            make("agy-fin-1111", "Personal Finance Dashboard"),
            make("agy-vox-c658", "VoxLoop"),
        ];

        let resp = match_dispatch_at_with_fallback(
            "Grow Dashboard, can you give me an update please?",
            &sessions,
            now,
            None,
            Some("agy-vox-c658"),
            Some(15),
        );
        assert_eq!(
            resp.matched.as_ref().expect("expected Growth Dashboard").session.peer,
            "agy-growth-9419"
        );
        assert!(resp.explicit_address);
        assert_eq!(resp.cleaned_body, "can you give me an update please?");
    }

    #[test]
    fn matches_multi_word_direct_period_and_plural_title_while_guarding_openers() {
        let now = Utc::now();
        let make = |peer: &str, harness: HarnessKind, project: &str, title: &str| RoutableSession {
            id: format!("agent-bus:{peer}"),
            peer: peer.to_string(),
            harness,
            host: "dev-box".to_string(),
            project: project.to_string(),
            title: Some(title.to_string()),
            nickname: None,
            source: SessionSource::AgentBus,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let sessions = vec![
            make(
                "agy-platform-9419",
                HarnessKind::Agy,
                "acme-platform",
                "Growth Dashboard",
            ),
            make(
                "agy-scratch-3337",
                HarnessKind::Agy,
                "scratch",
                "OPS dashboard & Dev",
            ),
            make(
                "claude-finance-dashboard",
                HarnessKind::Claude,
                "Personal_Finance_Dashboard",
                "Personal Finance Dashboard",
            ),
            make(
                "agy-scratch-c658",
                HarnessKind::Agy,
                "scratch",
                "VoxLoop: Architecture & Interactive Mockups",
            ),
        ];

        // Period-split STT truncation + pluralization must override active_notify.
        let period_repro = "Grow dashboards. I approved the new product description but I don't see it updated on the site yet so is the cron job running or do you need to trigger it manually?";
        let resp = match_dispatch_at_with_fallback(
            period_repro,
            &sessions,
            now,
            None,
            Some("agy-scratch-c658"),
            Some(15),
        );
        assert_eq!(
            resp.matched
                .as_ref()
                .expect("expected Growth Dashboard match")
                .session
                .peer,
            "agy-platform-9419"
        );
        assert!(resp.explicit_address);
        assert_eq!(resp.routed_by.as_deref(), Some("rules"));
        assert_eq!(
            resp.cleaned_body,
            "I approved the new product description but I don't see it updated on the site yet so is the cron job running or do you need to trigger it manually?"
        );

        // Vocative pluralization routes cleanly too.
        let vocative = match_dispatch_at("Growth dashboards, check the cron job", &sessions, now);
        assert_eq!(
            vocative
                .matched
                .as_ref()
                .expect("expected Growth Dashboard vocative match")
                .session
                .peer,
            "agy-platform-9419"
        );
        assert!(vocative.explicit_address);
        assert_eq!(vocative.cleaned_body, "check the cron job");

        // Negative guards: stopword + ambiguous dashboards and normal period openers must NOT route.
        for opener in [
            "Check dashboards. Everything looks fine.",
            "Good morning. Can you check the build?",
            "Great work. Thanks!",
            "Wait. Can you check the build?",
            "Great. Can you check the build?",
        ] {
            let guard = match_dispatch_at(opener, &sessions, now);
            assert!(
                guard.matched.is_none() && !guard.explicit_address,
                "expected no hijack for '{opener}', got: {:?}",
                guard.matched
            );
        }
    }

    #[test]
    fn breaks_sibling_project_tie_when_harness_prefix_precedes_project_name() {
        let now = Utc::now();
        let make = |peer: &str, title: &str| RoutableSession {
            id: format!("voxloop:{peer}"),
            peer: peer.to_string(),
            harness: HarnessKind::Claude,
            host: "dev-box".to_string(),
            project: "mobile-designer".to_string(),
            title: Some(title.to_string()),
            nickname: None,
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let sessions = vec![
            make("claude-mobile-designer", "Mobile designer 3D"),
            make("claude-designer-magento", "Designer Magento integration"),
            make("claude-designer-review", "Designer code maturity review"),
        ];

        let resp = match_dispatch_at(
            "Cloud Mobile Designer, please describe all details by voice.",
            &sessions,
            now,
        );
        assert_eq!(
            resp.matched
                .as_ref()
                .expect("expected claude-mobile-designer match")
                .session
                .peer,
            "claude-mobile-designer"
        );
        assert!(resp.explicit_address);
        assert_eq!(resp.cleaned_body, "please describe all details by voice.");
    }

    #[test]
    fn returns_empty_cleaned_body_for_bare_session_addresses_and_preserves_body_for_non_bare() {
        let now = Utc::now();
        let make = |peer: &str,
                    harness: HarnessKind,
                    project: &str,
                    title: &str,
                    nickname: Option<&str>| RoutableSession {
            id: format!("voxloop:{peer}"),
            peer: peer.to_string(),
            harness,
            host: "dev-box".to_string(),
            project: project.to_string(),
            title: Some(title.to_string()),
            nickname: nickname.map(str::to_string),
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now,
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let sessions = vec![
            make("agy-voxloop-c658", HarnessKind::Agy, "voxloop", "VoxLoop", None),
            make(
                "agy-growth-9419",
                HarnessKind::Agy,
                "acme-platform",
                "Growth Dashboard",
                None,
            ),
            make(
                "claude-mobile-fcc3",
                HarnessKind::Claude,
                "mobile-designer",
                "Mobile Designer",
                Some("Scotty"),
            ),
            make(
                "agy-main-ws",
                HarnessKind::Agy,
                "workspace",
                "Main Workspace",
                None,
            ),
            make(
                "agy-agent-bus-1111",
                HarnessKind::Agy,
                "agent-bus",
                "Agent Bus",
                None,
            ),
        ];

        // Bare session names (with optional greeting lead-ins, wrapper words, and trailing punctuation)
        // must return explicit_address=true, address_phrase=Some(...), and cleaned_body="".
        for (utterance, expected_peer) in [
            ("VoxLoop", "agy-voxloop-c658"),
            ("VoxLoop.", "agy-voxloop-c658"),
            ("VoxLoop:", "agy-voxloop-c658"),
            ("Hey VoxLoop", "agy-voxloop-c658"),
            ("Hey VoxLoop.", "agy-voxloop-c658"),
            ("Hey VoxLoop,", "agy-voxloop-c658"),
            ("Hi, VoxLoop!", "agy-voxloop-c658"),
            ("The VoxLoop session", "agy-voxloop-c658"),
            ("My VoxLoop tab.", "agy-voxloop-c658"),
            ("Growth Dashboard", "agy-growth-9419"),
            ("Growth Dashboard.", "agy-growth-9419"),
            ("Hey Growth Dashboard.", "agy-growth-9419"),
            ("Scotty", "claude-mobile-fcc3"),
            ("Scotty.", "claude-mobile-fcc3"),
            ("Hey Scotty", "claude-mobile-fcc3"),
            ("Mobile Designer", "claude-mobile-fcc3"),
            ("Main Workspace", "agy-main-ws"),
            ("Agent Bus", "agy-agent-bus-1111"),
            ("Main no wait, VoxLoop.", "agy-voxloop-c658"),
        ] {
            let resp = match_dispatch_at_with_fallback(
                utterance,
                &sessions,
                now,
                Some("Main Workspace"),
                Some("agy-growth-9419"),
                Some(10),
            );
            assert_eq!(
                resp.matched
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected match for bare '{utterance}'"))
                    .session
                    .peer,
                expected_peer,
                "wrong peer for bare '{utterance}'"
            );
            assert!(
                resp.explicit_address,
                "expected explicit_address=true for bare '{utterance}'"
            );
            assert_eq!(
                resp.address_phrase.as_deref(),
                Some(utterance),
                "expected address_phrase for bare '{utterance}'"
            );
            assert_eq!(
                resp.cleaned_body, "",
                "expected empty cleaned_body for bare '{utterance}', got '{}'",
                resp.cleaned_body
            );
        }

        // Non-bare utterances with action/stopword/answer/preposition/second-sentence content
        // must NEVER return an empty cleaned_body.
        for (utterance, expected_peer, expected_body) in [
            ("VoxLoop check", "agy-voxloop-c658", "VoxLoop check"),
            ("VoxLoop yes", "agy-voxloop-c658", "VoxLoop yes"),
            ("VoxLoop wait", "agy-voxloop-c658", "VoxLoop wait"),
            ("VoxLoop what", "agy-voxloop-c658", "VoxLoop what"),
            ("VoxLoop ok", "agy-voxloop-c658", "VoxLoop ok"),
            ("VoxLoop okay", "agy-voxloop-c658", "VoxLoop okay"),
            ("VoxLoop hello", "agy-voxloop-c658", "VoxLoop hello"),
            ("Okay, VoxLoop", "agy-voxloop-c658", "Okay, VoxLoop"),
            ("Agent Bus check", "agy-agent-bus-1111", "Agent Bus check"),
            (
                "Growth Dashboard how",
                "agy-growth-9419",
                "Growth Dashboard how",
            ),
            (
                "Growth Dashboard for today",
                "agy-growth-9419",
                "Growth Dashboard for today",
            ),
            (
                "VoxLoop. Check the build.",
                "agy-voxloop-c658",
                "Check the build.",
            ),
            (
                "VoxLoop? Check the build.",
                "agy-voxloop-c658",
                "VoxLoop? Check the build.",
            ),
            (
                "VoxLoop, check the build",
                "agy-voxloop-c658",
                "check the build",
            ),
        ] {
            let resp = match_dispatch_at(utterance, &sessions, now);
            assert_eq!(
                resp.matched
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected match for '{utterance}'"))
                    .session
                    .peer,
                expected_peer,
                "wrong peer for '{utterance}'"
            );
            assert!(
                resp.explicit_address,
                "expected explicit_address=true for '{utterance}'"
            );
            assert_eq!(
                resp.cleaned_body, expected_body,
                "unexpected cleaned_body for '{utterance}'"
            );
        }
    }

    #[tokio::test]
    async fn llm_dispatch_preserves_empty_cleaned_body_only_for_explicit_bare_address() {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, Mutex};

        let next_response = Arc::new(Mutex::new(json!({
            "peer": "agy-voxloop-c658",
            "explicit_address": true,
            "cleaned_body": "",
            "reason": "bare session switch"
        })));
        let state = next_response.clone();

        let app = Router::new().route(
            "/chat/completions",
            post(move || {
                let state = state.clone();
                async move {
                    let payload = state.lock().unwrap().clone();
                    Json(json!({
                        "choices": [{
                            "message": {
                                "content": payload.to_string()
                            }
                        }]
                    }))
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let now = Utc::now();
        let sessions = sample_sessions(now);
        let stage1 = match_dispatch_at("Box loop", &sessions, now);
        let base_url = format!("http://{addr}");
        let cfg = DispatchLlmConfig {
            base_url: &base_url,
            model: "test-model",
            api_key: None,
            timeout_ms: 2000,
        };

        // 1. Explicit bare address from LLM keeps cleaned_body="" and sets address_phrase.
        let bare = match_dispatch_via_llm(&cfg, "Box loop", &sessions, None, None, &stage1)
            .await
            .expect("expected LLM bare match");
        assert!(bare.explicit_address);
        assert_eq!(bare.address_phrase.as_deref(), Some("Box loop"));
        assert_eq!(bare.cleaned_body, "");
        assert_eq!(bare.matched.unwrap().session.peer, "agy-voxloop-c658");

        // 2. Non-explicit LLM route with empty cleaned_body still falls back to original transcript.
        *next_response.lock().unwrap() = json!({
            "peer": "agy-voxloop-c658",
            "explicit_address": false,
            "cleaned_body": "",
            "reason": "active notify reply"
        });
        let unaddressed =
            match_dispatch_via_llm(&cfg, "Yes go ahead", &sessions, Some("agy-voxloop-c658"), Some(5), &stage1)
                .await
                .expect("expected LLM non-explicit match");
        assert!(!unaddressed.explicit_address);
        assert!(unaddressed.address_phrase.is_none());
        assert_eq!(unaddressed.cleaned_body, "Yes go ahead");
    }

    #[test]
    fn matches_tight_one_word_direct_fuzzy_and_conversational_lead_ins() {
        let now = Utc::now();
        let make = |peer: &str,
                    project: &str,
                    title: &str,
                    nickname: Option<&str>| RoutableSession {
            id: format!("voxloop:{peer}"),
            peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: project.to_string(),
            title: Some(title.to_string()),
            nickname: nickname.map(str::to_string),
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now - ChronoDuration::seconds(10),
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let sessions = vec![
            make("agy-atlas-1111", "design-3d", "Atlas 3D Studio", Some("Atlas")),
            make("agy-beacon-2222", "infra", "Main Antigravity", Some("Beacon")),
            make("agy-voxloop-3333", "voxloop", "VoxLoop", None),
            make("agy-cortex-4444", "cortex", "Cortex Storefront", None),
        ];

        // 1-word tight fuzzy for DirectVocative and DirectPeriod
        for (transcript, expected_peer, expected_body) in [
            ("Etlas, check the render.", "agy-atlas-1111", "check the render."),
            ("Etlas. Check the render.", "agy-atlas-1111", "Check the render."),
            ("Beakon. Check the logs.", "agy-beacon-2222", "Check the logs."),
            ("Voxlub. Check the build.", "agy-voxloop-3333", "Check the build."),
            ("Kortex. Check the storefront.", "agy-cortex-4444", "Check the storefront."),
            // Conversational lead-ins before direct address (including fuzzy & period forms)
            (
                "All right, Etlas, I will send you an image now, Atlas.",
                "agy-atlas-1111",
                "I will send you an image now, Atlas.",
            ),
            ("Alright, Atlas. Check this.", "agy-atlas-1111", "Check this."),
            ("Okay, VoxLoop, can you check the logs?", "agy-voxloop-3333", "can you check the logs?"),
            ("Ok Beacon, I signed in.", "agy-beacon-2222", "I signed in."),
            ("So VoxLoop, check the diff.", "agy-voxloop-3333", "check the diff."),
            ("And Beacon, check the tunnel.", "agy-beacon-2222", "check the tunnel."),
            ("Well, Atlas, try again.", "agy-atlas-1111", "try again."),
            ("Yeah, VoxLoop, run the build.", "agy-voxloop-3333", "run the build."),
            // DirectPeriod joined-phrase threshold lowered to >= 6 + regular DirectPeriod
            ("Vov loop. Check this please.", "agy-voxloop-3333", "Check this please."),
            ("VoxLoop. So I'm thinking about the layout.", "agy-voxloop-3333", "So I'm thinking about the layout."),
        ] {
            let resp = match_dispatch_at_with_fallback(
                transcript,
                &sessions,
                now,
                Some("Beacon"),
                Some("agy-cortex-4444"),
                Some(10),
            );
            assert_eq!(
                resp.matched
                    .as_ref()
                    .unwrap_or_else(|| panic!("expected match for '{transcript}'"))
                    .session
                    .peer,
                expected_peer,
                "wrong session for '{transcript}'"
            );
            assert!(
                resp.explicit_address,
                "expected explicit_address=true for '{transcript}'"
            );
            assert_eq!(
                resp.cleaned_body, expected_body,
                "wrong cleaned_body for '{transcript}'"
            );
        }

        // Negative false-positive guards: everyday openers must NEVER false-match
        for opener in [
            "Alright, let's check the logs.",
            "Sorry, that was for someone else.",
            "First, let's run the build.",
            "Okay, sounds good.",
            "Yeah, I think so.",
            "Listen, we should deploy later.",
            "Thanks, that looks great.",
            "Great. Let's ship it.",
        ] {
            let resp = match_dispatch_at(opener, &sessions, now);
            assert!(
                resp.matched.is_none() && !resp.explicit_address,
                "expected no false-positive match for '{opener}', got: {:?}",
                resp.matched
            );
        }
    }

    #[test]
    fn matches_unpunctuated_opening_and_trailing_vocative_with_clean_body() {
        let now = Utc::now();
        let make = |peer: &str,
                    project: &str,
                    title: &str,
                    nickname: Option<&str>| RoutableSession {
            id: format!("voxloop:{peer}"),
            peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: project.to_string(),
            title: Some(title.to_string()),
            nickname: nickname.map(str::to_string),
            source: SessionSource::Voxloop,
            listening: true,
            last_seen_at: now - ChronoDuration::seconds(10),
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };
        let sessions = vec![
            make("agy-beacon-2222", "infra", "Main Antigravity", Some("Beacon")),
            make("agy-voxloop-3333", "voxloop", "VoxLoop", None),
            make("agy-atlas-1111", "design-3d", "Atlas 3D Studio", Some("Atlas")),
        ];

        // Unpunctuated opening exact nickname address (bare or after 1-word connector)
        let beacon = match_dispatch_at("Beacon I've signed in the other one now.", &sessions, now);
        assert_eq!(
            beacon.matched.as_ref().expect("expected Beacon").session.peer,
            "agy-beacon-2222"
        );
        assert!(beacon.explicit_address);
        assert_eq!(beacon.cleaned_body, "I've signed in the other one now.");

        let and_beacon = match_dispatch_at("And Beacon so yeah, I signed in.", &sessions, now);
        assert_eq!(
            and_beacon
                .matched
                .as_ref()
                .expect("expected Beacon after And")
                .session
                .peer,
            "agy-beacon-2222"
        );
        assert!(and_beacon.explicit_address);
        assert_eq!(and_beacon.cleaned_body, "so yeah, I signed in.");

        // Trailing vocative fallback (exact and tight fuzzy)
        let trailing_vox = match_dispatch_at("Can you check the build, VoxLoop?", &sessions, now);
        assert_eq!(
            trailing_vox
                .matched
                .as_ref()
                .expect("expected trailing VoxLoop")
                .session
                .peer,
            "agy-voxloop-3333"
        );
        assert!(trailing_vox.explicit_address);
        assert_eq!(trailing_vox.address_phrase.as_deref(), Some("VoxLoop"));
        assert_eq!(trailing_vox.cleaned_body, "Can you check the build?");

        let trailing_beacon = match_dispatch_at("Send me another test, Beacon.", &sessions, now);
        assert_eq!(
            trailing_beacon
                .matched
                .as_ref()
                .expect("expected trailing Beacon")
                .session
                .peer,
            "agy-beacon-2222"
        );
        assert!(trailing_beacon.explicit_address);
        assert_eq!(trailing_beacon.cleaned_body, "Send me another test.");

        let trailing_atlas = match_dispatch_at(
            "All right, I will send you an image now, Atlas.",
            &sessions,
            now,
        );
        assert_eq!(
            trailing_atlas
                .matched
                .as_ref()
                .expect("expected trailing Atlas")
                .session
                .peer,
            "agy-atlas-1111"
        );
        assert!(trailing_atlas.explicit_address);
        assert_eq!(
            trailing_atlas.cleaned_body,
            "All right, I will send you an image now."
        );

        let trailing_fuzzy = match_dispatch_at("Can you check the render, Etlas?", &sessions, now);
        assert_eq!(
            trailing_fuzzy
                .matched
                .as_ref()
                .expect("expected trailing fuzzy Atlas")
                .session
                .peer,
            "agy-atlas-1111"
        );
        assert!(trailing_fuzzy.explicit_address);
        assert_eq!(trailing_fuzzy.cleaned_body, "Can you check the render?");
    }

    #[test]
    fn prefers_live_listening_session_over_stale_non_listening_twin() {
        let now = Utc::now();
        let make = |peer: &str, listening: bool, age_mins: i64| RoutableSession {
            id: format!("voxloop:{peer}"),
            peer: peer.to_string(),
            harness: HarnessKind::Agy,
            host: "dev-box".to_string(),
            project: "voxloop".to_string(),
            title: Some("VoxLoop".to_string()),
            nickname: None,
            source: SessionSource::Voxloop,
            listening,
            last_seen_at: now - ChronoDuration::minutes(age_mins),
            last_interaction_at: None,
            last_voice_id: None,
            assigned_voice: None,
            voice_label: None,
            voice_style_hint: None,
        };

        // Live listening session vs stale non-listening session with identical name -> live wins!
        let live_vs_stale = vec![
            make("agy-voxloop-live", true, 1),
            make("agy-voxloop-stale", false, 180),
        ];
        let resp = match_dispatch_at("VoxLoop, check the build", &live_vs_stale, now);
        assert_eq!(
            resp.matched
                .as_ref()
                .expect("expected live listening VoxLoop to win")
                .session
                .peer,
            "agy-voxloop-live"
        );
        assert!(resp.explicit_address);
        assert_eq!(resp.cleaned_body, "check the build");

        // Two live listening sessions with identical name -> still treated as ambiguous!
        let two_live = vec![
            make("agy-voxloop-live-a", true, 1),
            make("agy-voxloop-live-b", true, 2),
        ];
        let ambiguous = match_dispatch_at("VoxLoop, check the build", &two_live, now);
        assert!(
            ambiguous.matched.is_none(),
            "two live listening twins must remain ambiguous, got: {:?}",
            ambiguous.matched
        );
        assert!(!ambiguous.explicit_address);
    }
}
