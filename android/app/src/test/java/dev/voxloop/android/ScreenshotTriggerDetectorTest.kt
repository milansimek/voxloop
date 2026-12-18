package dev.voxloop.android

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ScreenshotTriggerDetectorTest {

    @Test
    fun matchesAllNaturalSpokenScreenshotCommandsCaseInsensitively() {
        val positiveTranscripts = listOf(
            "attach screenshot",
            "Please attach a screenshot of this error.",
            "Can you attach the screenshot too?",
            "Hey agent, attach my screen right now",
            "Take a screenshot and check the layout",
            "TAKE SCREENSHOT please",
            "Send a screenshot to the backend agent",
            "send screenshot of this modal",
            "Include a screenshot with my reply",
            "include screenshot",
            "Screenshot this for me!",
            "Can you look at my screen? The button is misaligned.",
            "Do you see my screen right now?",
            "Let me show you my screen so you can debug it.",
            "attach   a   screenshot",
            "attach my last screenshot",
            "attach last screenshot",
            "attach latest screenshot",
            "Can you attach the latest screenshot for review?",
            "send my last screenshot",
            "send latest screenshot please",
        )

        for (transcript in positiveTranscripts) {
            assertTrue(
                "Expected trigger to match: \"$transcript\"",
                ScreenshotTriggerDetector.shouldAutoAttachScreenshot(transcript),
            )
        }
    }

    @Test
    fun rejectsIncidentalMentionsAndNonTriggerSentences() {
        val negativeTranscripts = listOf(
            "",
            "   ",
            "screenshot feature",
            "we talked about screenshots yesterday",
            "the screenshot button looks great",
            "did you finish building the screenshot service?",
            "my screen brightness is low",
            "let's attach the log file",
            "take a break for five minutes",
            "send a message to the designer",
            "unattach screenshot",
            "look at my keyboard",
            "show you my calendar tomorrow",
        )

        for (transcript in negativeTranscripts) {
            assertFalse(
                "Expected trigger NOT to match: \"$transcript\"",
                ScreenshotTriggerDetector.shouldAutoAttachScreenshot(transcript),
            )
        }
    }
}
