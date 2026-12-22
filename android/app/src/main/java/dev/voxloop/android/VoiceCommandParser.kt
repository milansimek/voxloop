package dev.voxloop.android

/**
 * Pure Kotlin parser for spoken UI navigation commands (e.g. "Switch chat Scotty",
 * "Hey VoxLoop, open chat Growth Dashboard") so Android Hands-Free and Floating PTT
 * intercept them locally before agent routing and never forward command text to an agent.
 *
 * Mirrors the matching rules in `web/src/lib/voiceCommands.ts`.
 */
object VoiceCommandParser {

    private const val MAX_TARGET_WORDS = 8
    private const val MAX_EXPLICIT_DISPATCH_WORDS = 6

    private val LEADING_FILLER_REGEX = Regex(
        pattern = """^(?:(?:(?:ok|okay|hey)[,\s]+)?(?:vox\s*loop|voice\s+inbox)|okay|ok|please)(?:[\s,.:;!—–-]+|$)""",
        option = RegexOption.IGNORE_CASE,
    )

    private val TRAILING_PUNCTUATION_REGEX = Regex("""[.?!,\s]+$""")

    private val TRAILING_PLEASE_REGEX = Regex(
        pattern = """(?:,\s*|\s+)please$""",
        option = RegexOption.IGNORE_CASE,
    )

    private val SWITCH_CHAT_REGEX = Regex(
        pattern = """^(?:switch|open|show|go[\s,:-]+to)[\s,:-]+(?:to[\s,:-]+)?(?:the[\s,:-]+)?(?:chat|thread|tab|session)(?:[\s,:-]+(?:to|with|for)(?=[\s,:-]))?[\s,:-]+(.+)$""",
        option = RegexOption.IGNORE_CASE,
    )

    private val BARE_FILLER_TARGET_REGEX = Regex(
        pattern = """^(?:to|with|for|the|a|an|please)$""",
        option = RegexOption.IGNORE_CASE,
    )

    private val MULTI_SENTENCE_REGEX = Regex("""[.?!]\s+\S""")

    private val WHITESPACE_REGEX = Regex("""\s+""")

    private val MATCH_QUERY_DELIMITERS_REGEX = Regex("""[:,!\n]+|\s+[—–-]\s+""")

    private val CANCEL_TRAILING_PUNCT_REGEX = Regex("""[\s.?!,;:'"”’…—–-]+$""")

    private val CANCEL_TRAILING_PLEASE_REGEX = Regex(
        pattern = """[\s,;—–-]+please$""",
        option = RegexOption.IGNORE_CASE,
    )

    private val CANCEL_LEADING_FILLER_REGEX = Regex(
        pattern = """^(?:oh|uh|um|wait|no|actually|sorry|ok|okay|well)(?:[\s,.;:!—–-]+|$)""",
        option = RegexOption.IGNORE_CASE,
    )

    private val STANDALONE_CANCEL_REGEX = Regex(
        pattern = """^(?:cancel(?:\s+(?:that|this|it|message|the\s+message))?|scratch\s+that|never\s*mind|forget\s+(?:it|that)|discard(?:\s+(?:that|message))?|abort(?:\s+(?:that|message))?|disregard(?:\s+that)?|ignore\s+that)$""",
        option = RegexOption.IGNORE_CASE,
    )

    private val TRAILING_CANCEL_SUFFIX_REGEX = Regex(
        pattern = """(?:^|[\s,.;:!?—–-]+)(?:cancel\s+(?:that|this|message|the\s+message)|scratch\s+that|never\s*mind|forget\s+(?:it|that)|discard\s+(?:that|message)|abort\s+message|disregard\s+that)$""",
        option = RegexOption.IGNORE_CASE,
    )

    private val NEGATED_CANCEL_GUARD_REGEX = Regex(
        pattern = """\b(?:don['’]?t|do\s+not)\s+(?:forget\s+(?:it|that)|cancel\s+(?:that|this|message|the\s+message)|scratch\s+that|discard\s+(?:that|message)|abort\s+message|disregard\s+that)$""",
        option = RegexOption.IGNORE_CASE,
    )

    private val UNPIN_LEADING_FILLER_REGEX = Regex(
        pattern = """^(?:(?:(?:ok|okay|hey)[,\s]+)?vox\s*loop|hey|okay|ok|please|oh|uh|um|well)(?:[\s,.;:!—–-]+|$)""",
        option = RegexOption.IGNORE_CASE,
    )

    private val STANDALONE_UNPIN_REGEX = Regex(
        pattern = """^(?:unpin(?:\s+(?:the\s+|this\s+|current\s+)?(?:session|chat|target|agent|thread|tab|conversation|it))?|unlock\s+(?:the\s+|this\s+|current\s+)?(?:session|chat|target|agent|thread|tab|conversation)|(?:clear|remove|release|disable|turn\s+off)\s+(?:the\s+|this\s+|current\s+)?(?:pin|pinned\s+(?:session|chat|target|agent)|session\s+pin|chat\s+pin|target\s+pin)|stop\s+pinning)$""",
        option = RegexOption.IGNORE_CASE,
    )

    /**
     * Returns `true` when [transcript] is a standalone spoken command to unpin/unlock the
     * currently pinned session (e.g. `"unpin"`, `"unpin session"`, `"unlock chat"`,
     * `"clear pin"`, `"remove pin"`, `"stop pinning"`), allowing optional leading fillers
     * (`"hey"`, `"okay"`, `"please"`, `"VoxLoop"`) and optional trailing `"please"` /
     * punctuation. Normal sentences mentioning `"unpin"` in context return `false`.
     */
    fun isUnpinCommand(transcript: String): Boolean {
        var cleaned = transcript.trim().trimStart('"', '\'', '“', '‘')
        if (cleaned.isEmpty()) return false

        cleaned = CANCEL_TRAILING_PUNCT_REGEX.replace(cleaned, "").trim()
        if (cleaned.isEmpty()) return false

        cleaned = CANCEL_TRAILING_PLEASE_REGEX.replace(cleaned, "").trim()
        cleaned = CANCEL_TRAILING_PUNCT_REGEX.replace(cleaned, "").trim()
        if (cleaned.isEmpty()) return false

        var standalone = cleaned
        for (i in 0 until 6) {
            val match = UNPIN_LEADING_FILLER_REGEX.find(standalone) ?: break
            standalone = standalone.substring(match.range.last + 1).trimStart()
            if (standalone.isEmpty()) break
        }
        return standalone.isNotEmpty() && STANDALONE_UNPIN_REGEX.matches(standalone)
    }

    /**
     * Returns `true` when [transcript] is a spoken command to cancel/discard the current
     * voice utterance — either as a standalone cancel phrase (with optional leading fillers
     * and trailing "please") or as an explicit self-cancel suffix at the very end of a longer
     * draft (e.g. "Deploy to prod, wait, scratch that.").
     *
     * Guards against false positives such as `"cancel the order"`, `"please cancel that deployment"`,
     * `"never mind the warning, fix X"`, and `"don't forget it"` / `"do not forget that"`.
     */
    fun isCancelUtteranceCommand(transcript: String): Boolean {
        var cleaned = transcript.trim().trimStart('"', '\'', '“', '‘')
        if (cleaned.isEmpty()) return false

        cleaned = CANCEL_TRAILING_PUNCT_REGEX.replace(cleaned, "").trim()
        if (cleaned.isEmpty()) return false

        cleaned = CANCEL_TRAILING_PLEASE_REGEX.replace(cleaned, "").trim()
        cleaned = CANCEL_TRAILING_PUNCT_REGEX.replace(cleaned, "").trim()
        if (cleaned.isEmpty()) return false

        if (NEGATED_CANCEL_GUARD_REGEX.containsMatchIn(cleaned)) {
            return false
        }

        var standalone = cleaned
        for (i in 0 until 6) {
            val match = CANCEL_LEADING_FILLER_REGEX.find(standalone) ?: break
            standalone = standalone.substring(match.range.last + 1).trimStart()
            if (standalone.isEmpty()) break
        }
        if (standalone.isNotEmpty() && STANDALONE_CANCEL_REGEX.matches(standalone)) {
            return true
        }

        return TRAILING_CANCEL_SUFFIX_REGEX.containsMatchIn(cleaned)
    }

    /**
     * Parses a spoken "switch/open/show/go to chat|thread|tab|session <target>" command.
     * Returns the trimmed non-empty target query, or `null` for normal messages,
     * multi-sentence utterances, or targets exceeding 8 words.
     */
    fun parseSwitchChatCommand(transcript: String): String? {
        var working = transcript.trim()
        if (working.isEmpty()) return null

        while (true) {
            val match = LEADING_FILLER_REGEX.find(working) ?: break
            working = working.substring(match.range.last + 1).trimStart()
            if (working.isEmpty()) return null
        }

        working = TRAILING_PUNCTUATION_REGEX.replace(working, "").trim()
        if (working.isEmpty()) return null

        val cmdMatch = SWITCH_CHAT_REGEX.matchEntire(working) ?: return null
        var target = cmdMatch.groupValues[1].trim()
        target = TRAILING_PUNCTUATION_REGEX.replace(target, "").trim()
        target = TRAILING_PLEASE_REGEX.replace(target, "").trim()
        target = TRAILING_PUNCTUATION_REGEX.replace(target, "").trim()

        if (target.isEmpty() || BARE_FILLER_TARGET_REGEX.matches(target)) return null
        if (MULTI_SENTENCE_REGEX.containsMatchIn(target)) return null

        val wordCount = target.split(WHITESPACE_REGEX).count { it.isNotEmpty() }
        if (wordCount == 0 || wordCount > MAX_TARGET_WORDS) return null

        return target
    }

    /**
     * Returns `true` only when a matched utterance explicitly addressed a session
     * (`explicitAddress == true`), leaves no remaining message body after stripping
     * trailing punctuation, and has no attachments — indicating a bare session name
     * spoken to switch chat without sending an empty message.
     */
    fun isBareSessionAddress(
        explicitAddress: Boolean,
        cleanedBody: String,
        hasAttachments: Boolean,
    ): Boolean {
        if (hasAttachments || !explicitAddress) return false
        return cleanedBody.trim().trimEnd('.', '?', '!', ',', ';', ':').isEmpty()
    }

    /**
     * Formats a parsed switch-chat target query for `/api/v1/voice/dispatch/match` so the server's
     * explicit phonetic/fuzzy matcher handles short names (e.g. "ops") and fuzzy pronunciations
     * cleanly with `explicit_address = true`.
     */
    fun formatSwitchChatMatchQuery(targetQuery: String): String {
        val cleaned = MATCH_QUERY_DELIMITERS_REGEX
            .replace(targetQuery.trim(), " ")
            .replace(WHITESPACE_REGEX, " ")
            .trim()
        if (cleaned.isEmpty()) return ""
        val wordCount = cleaned.split(' ').count { it.isNotEmpty() }
        return if (wordCount <= MAX_EXPLICIT_DISPATCH_WORDS) {
            "send to $cleaned: switch"
        } else {
            cleaned
        }
    }
}
