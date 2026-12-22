package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VoiceCommandParserTest {

    @Test
    fun parsesDirectAndWakePrefixedSwitchChatCommands() {
        assertEquals("Scotty", VoiceCommandParser.parseSwitchChatCommand("Switch chat Scotty."))
        assertEquals(
            "Growth Dashboard",
            VoiceCommandParser.parseSwitchChatCommand("Hey VoxLoop, switch chat to Growth Dashboard"),
        )
        assertEquals(
            "mobile designer",
            VoiceCommandParser.parseSwitchChatCommand("open chat mobile designer"),
        )
        assertEquals(
            "voice inbox",
            VoiceCommandParser.parseSwitchChatCommand("go to session voice inbox"),
        )
        assertEquals(
            "ops",
            VoiceCommandParser.parseSwitchChatCommand("show thread ops"),
        )
    }

    @Test
    fun parsesOptionalFillersArticlesAndVariants() {
        assertEquals(
            "Scotty",
            VoiceCommandParser.parseSwitchChatCommand("Okay, please switch to chat Scotty!"),
        )
        assertEquals(
            "Growth Dashboard",
            VoiceCommandParser.parseSwitchChatCommand("Voice inbox, switch to the session Growth Dashboard?"),
        )
        assertEquals(
            "ops",
            VoiceCommandParser.parseSwitchChatCommand("VoxLoop. Open the tab ops, please."),
        )
        assertEquals(
            "billing-api v1.2",
            VoiceCommandParser.parseSwitchChatCommand("ok show chat billing-api v1.2."),
        )
        assertEquals(
            "one two three four five six seven eight",
            VoiceCommandParser.parseSwitchChatCommand(
                "Switch chat one two three four five six seven eight",
            ),
        )
    }

    @Test
    fun parsesCommaAndColonSeparatedSwitchChatCommands() {
        assertEquals(
            "VoxLoop",
            VoiceCommandParser.parseSwitchChatCommand("Switch, Chat, VoxLoop"),
        )
        assertEquals(
            "Alpha",
            VoiceCommandParser.parseSwitchChatCommand("Switch, to chat, Alpha"),
        )
        assertEquals(
            "Three.js",
            VoiceCommandParser.parseSwitchChatCommand("Open, chat: Three.js"),
        )
        assertEquals(
            "Growth Dashboard",
            VoiceCommandParser.parseSwitchChatCommand(
                "Hey VoxLoop, switch, chat, Growth Dashboard",
            ),
        )
        assertEquals(
            "Beta",
            VoiceCommandParser.parseSwitchChatCommand("Switch, to, the, session: Beta"),
        )
        assertNull(
            VoiceCommandParser.parseSwitchChatCommand("Switch chat Alpha. Tell him to deploy now."),
        )
        assertNull(
            VoiceCommandParser.parseSwitchChatCommand("Please switch the branch to main"),
        )
    }

    @Test
    fun rejectsNormalMessagesMultiSentenceUtterancesAndOverlongTargets() {
        assertNull(VoiceCommandParser.parseSwitchChatCommand(""))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("   "))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("Hey VoxLoop"))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("Switch chat"))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("Switch chat to"))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("Switch chat to..."))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("Switch chat please"))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("Run the unit tests and deploy"))
        assertNull(VoiceCommandParser.parseSwitchChatCommand("Please switch the branch to main"))

        // Multi-sentence utterances must not be hijacked as UI commands.
        assertNull(
            VoiceCommandParser.parseSwitchChatCommand("Switch chat Scotty. Tell him to deploy now."),
        )
        assertNull(
            VoiceCommandParser.parseSwitchChatCommand("Open chat ops? Wait no check billing"),
        )
        assertNull(
            VoiceCommandParser.parseSwitchChatCommand("Show thread alpha! Restart the worker"),
        )

        // Targets over 8 words are rejected.
        assertNull(
            VoiceCommandParser.parseSwitchChatCommand(
                "Switch chat one two three four five six seven eight nine",
            ),
        )
    }

    @Test
    fun formatsSwitchChatMatchQueryForServerFuzzyMatcher() {
        assertEquals("send to Scotty: switch", VoiceCommandParser.formatSwitchChatMatchQuery("Scotty"))
        assertEquals(
            "send to Growth Dashboard: switch",
            VoiceCommandParser.formatSwitchChatMatchQuery("Growth Dashboard"),
        )
        assertEquals("send to ops: switch", VoiceCommandParser.formatSwitchChatMatchQuery("ops"))
        assertEquals(
            "send to billing-api v1.2: switch",
            VoiceCommandParser.formatSwitchChatMatchQuery("billing-api v1.2"),
        )
        assertEquals(
            "send to ops dev: switch",
            VoiceCommandParser.formatSwitchChatMatchQuery("ops: dev!"),
        )
        assertEquals(
            "one two three four five six seven",
            VoiceCommandParser.formatSwitchChatMatchQuery("one two three four five six seven"),
        )
        assertEquals("", VoiceCommandParser.formatSwitchChatMatchQuery("   "))
    }

    @Test
    fun detectsBareSessionAddressOnlyWhenExplicitEmptyBodyAndNoAttachments() {
        assertTrue(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = "",
                hasAttachments = false,
            ),
        )
        assertTrue(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = "   ",
                hasAttachments = false,
            ),
        )
        assertTrue(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = ".",
                hasAttachments = false,
            ),
        )
        assertTrue(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = " ...?!,;: ",
                hasAttachments = false,
            ),
        )

        // Never intercept when attachments/shared content are present.
        assertFalse(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = "",
                hasAttachments = true,
            ),
        )
        assertFalse(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = ".",
                hasAttachments = true,
            ),
        )

        // Never intercept unaddressed fallback matches.
        assertFalse(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = false,
                cleanedBody = "",
                hasAttachments = false,
            ),
        )
        assertFalse(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = false,
                cleanedBody = ".",
                hasAttachments = false,
            ),
        )

        // Never intercept utterances that still have a message body.
        assertFalse(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = "check server",
                hasAttachments = false,
            ),
        )
        assertFalse(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = true,
                cleanedBody = "status?",
                hasAttachments = false,
            ),
        )
    }

    @Test
    fun parseDispatchMatchResponsePreservesEmptyCleanedBodyForBareAddress() {
        val bareJson = """
            {
              "matched": {
                "session": {
                  "peer": "peer-scotty",
                  "source": "agent-bus",
                  "nickname": "Scotty"
                }
              },
              "cleaned_body": "",
              "explicit_address": true
            }
        """.trimIndent()
        val bareMatch = VoxLoopApiClient.parseDispatchMatchResponse(bareJson, "Scotty.")
        assertNotNull(bareMatch)
        assertEquals("peer-scotty", bareMatch!!.peer)
        assertEquals("Scotty", bareMatch.displayName)
        assertEquals("", bareMatch.cleanedBody)
        assertTrue(bareMatch.explicitAddress)
        assertTrue(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = bareMatch.explicitAddress,
                cleanedBody = bareMatch.cleanedBody,
                hasAttachments = false,
            ),
        )

        val messageJson = """
            {
              "matched": {
                "session": {
                  "peer": "peer-scotty",
                  "source": "agent-bus",
                  "nickname": "Scotty"
                }
              },
              "cleaned_body": "check server",
              "explicit_address": true
            }
        """.trimIndent()
        val messageMatch = VoxLoopApiClient.parseDispatchMatchResponse(
            messageJson,
            "Scotty, check server",
        )
        assertNotNull(messageMatch)
        assertEquals("check server", messageMatch!!.cleanedBody)
        assertFalse(
            VoiceCommandParser.isBareSessionAddress(
                explicitAddress = messageMatch.explicitAddress,
                cleanedBody = messageMatch.cleanedBody,
                hasAttachments = false,
            ),
        )

        val missingCleanedBodyJson = """
            {
              "matched": {
                "session": {
                  "peer": "peer-scotty",
                  "source": "agent-bus",
                  "nickname": "Scotty"
                }
              },
              "explicit_address": true
            }
        """.trimIndent()
        val fallbackMatch = VoxLoopApiClient.parseDispatchMatchResponse(
            missingCleanedBodyJson,
            "Scotty, check server",
        )
        assertNotNull(fallbackMatch)
        assertEquals("Scotty, check server", fallbackMatch!!.cleanedBody)
    }

    @Test
    fun detectsStandaloneCancelUtteranceCommandsWithFillersAndPunctuation() {
        val positiveStandalone = listOf(
            "cancel",
            "Cancel.",
            "cancel that",
            "cancel this",
            "cancel it",
            "cancel message",
            "cancel the message",
            "scratch that",
            "never mind",
            "nevermind",
            "forget it",
            "forget that",
            "discard",
            "discard that",
            "discard message",
            "abort",
            "abort that",
            "abort message",
            "disregard",
            "disregard that",
            "ignore that",
            "Oh, wait, cancel that, please!",
            "Uh, um, never mind.",
            "No, actually, scratch that please...",
            "Sorry, forget it!",
            "Okay, well, discard message, please.",
        )

        for (phrase in positiveStandalone) {
            assertTrue("Expected standalone cancel match for: $phrase", VoiceCommandParser.isCancelUtteranceCommand(phrase))
        }
    }

    @Test
    fun detectsTrailingSelfCancelSuffixAtEndOfLongerDraft() {
        val positiveTrailing = listOf(
            "Hey Scotty deploy to prod, wait, scratch that.",
            "Check the build logs — never mind!",
            "Restart the worker and run migrations, nevermind.",
            "Tell ops to roll back, cancel that please.",
            "Ask Alice about the invoice, cancel this",
            "Update the homepage copy, cancel message.",
            "Send the release notes, cancel the message!",
            "Actually tell Bob to wait... forget it.",
            "Look into the timeout error, forget that, please.",
            "Check the database replica, discard that.",
            "Deploy the hotfix, discard message",
            "Open the ticket, abort message.",
            "Run the benchmark suite, disregard that.",
        )

        for (phrase in positiveTrailing) {
            assertTrue("Expected trailing self-cancel match for: $phrase", VoiceCommandParser.isCancelUtteranceCommand(phrase))
        }
    }

    @Test
    fun rejectsNormalMessagesAndNegatedForgetPhrasesFromCancelDetection() {
        val negativeCases = listOf(
            "",
            "   ",
            "...",
            "cancel the order",
            "please cancel that deployment",
            "never mind the warning, fix X",
            "don't forget it",
            "do not forget it",
            "don't forget that",
            "do not forget that",
            "Hey Scotty, don't forget it.",
            "Please do not forget that!",
            "Remember, don’t forget that, please.",
            "Ask ops to cancel",
            "Tell him we can ignore that",
            "We should discard",
            "Click abort",
            "Run the unit tests and deploy",
        )

        for (phrase in negativeCases) {
            assertFalse("Expected non-cancel for: $phrase", VoiceCommandParser.isCancelUtteranceCommand(phrase))
        }
    }

    @Test
    fun detectsStandaloneUnpinCommandsWithOptionalFillersAndPunctuation() {
        val positiveCases = listOf(
            "unpin",
            "Unpin.",
            "unpin session",
            "unpin the session",
            "unpin chat",
            "unpin target",
            "unpin agent",
            "unlock session",
            "unlock chat",
            "unlock target",
            "clear pin",
            "clear the pin",
            "remove pin",
            "remove the pin",
            "stop pinning",
            "please unpin",
            "Hey, unpin session, please!",
            "Okay, unlock chat.",
            "Hey VoxLoop, clear pin please!",
            "Ok, please remove pin...",
            "Well, stop pinning!",
        )

        for (phrase in positiveCases) {
            assertTrue("Expected unpin match for: $phrase", VoiceCommandParser.isUnpinCommand(phrase))
        }
    }

    @Test
    fun rejectsNormalSentencesMentioningUnpinOrUnlock() {
        val negativeCases = listOf(
            "",
            "   ",
            "...",
            "please",
            "can you add an unpin button to the header",
            "please don't unpin this session",
            "why did the chat unpin itself",
            "unpin the tab in chrome and restart the build",
            "unlock",
            "unlock the database migration lock",
            "clear pin code from the login form",
            "remove pin icon from the toolbar",
            "stop pinning dependencies in Cargo.toml",
        )

        for (phrase in negativeCases) {
            assertFalse("Expected non-unpin for: $phrase", VoiceCommandParser.isUnpinCommand(phrase))
        }
    }
}
