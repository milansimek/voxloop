package dev.voxloop.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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
}
