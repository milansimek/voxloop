package dev.voxloop.android

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ActiveSpeakerPolicyTest {

    @Test
    fun shouldPlayIncomingAudioRequiresAutoPlayNotDndAndActiveSpeaker() {
        // Non-active speaker must never play even when autoPlay is on and DND is off.
        assertFalse(
            ActiveSpeakerPolicy.shouldPlayIncomingAudio(
                autoPlayAudio = true,
                dndEnabled = false,
                isActiveSpeaker = false,
            ),
        )
        // DND enabled blocks playback even on the active speaker.
        assertFalse(
            ActiveSpeakerPolicy.shouldPlayIncomingAudio(
                autoPlayAudio = true,
                dndEnabled = true,
                isActiveSpeaker = true,
            ),
        )
        // Auto-play disabled blocks playback even on the active speaker.
        assertFalse(
            ActiveSpeakerPolicy.shouldPlayIncomingAudio(
                autoPlayAudio = false,
                dndEnabled = false,
                isActiveSpeaker = true,
            ),
        )
        // Only plays when all three conditions hold.
        assertTrue(
            ActiveSpeakerPolicy.shouldPlayIncomingAudio(
                autoPlayAudio = true,
                dndEnabled = false,
                isActiveSpeaker = true,
            ),
        )
    }

    @Test
    fun shouldShowReplyPopoverRequiresActiveSpeakerAndNotDnd() {
        assertFalse(
            ActiveSpeakerPolicy.shouldShowReplyPopover(
                dndEnabled = false,
                isActiveSpeaker = false,
            ),
        )
        assertFalse(
            ActiveSpeakerPolicy.shouldShowReplyPopover(
                dndEnabled = true,
                isActiveSpeaker = true,
            ),
        )
        assertTrue(
            ActiveSpeakerPolicy.shouldShowReplyPopover(
                dndEnabled = false,
                isActiveSpeaker = true,
            ),
        )
    }

    @Test
    fun shouldAutoClaimOnConnectOnlyWhenForegroundedAndAutoPlayEnabled() {
        // Background SSE reconnect must never steal active speaker.
        assertFalse(
            ActiveSpeakerPolicy.shouldAutoClaimOnConnect(
                autoPlayAudio = true,
                isAppInForeground = false,
            ),
        )
        assertFalse(
            ActiveSpeakerPolicy.shouldAutoClaimOnConnect(
                autoPlayAudio = false,
                isAppInForeground = true,
            ),
        )
        assertTrue(
            ActiveSpeakerPolicy.shouldAutoClaimOnConnect(
                autoPlayAudio = true,
                isAppInForeground = true,
            ),
        )
    }

    @Test
    fun shouldAutoClaimOnEmptySnapshotOnlyWhenNoActiveSpeakerExists() {
        assertTrue(
            ActiveSpeakerPolicy.shouldAutoClaimOnEmptySnapshot(
                autoPlayAudio = true,
                activeSpeakerDeviceId = "",
            ),
        )
        assertTrue(
            ActiveSpeakerPolicy.shouldAutoClaimOnEmptySnapshot(
                autoPlayAudio = true,
                activeSpeakerDeviceId = "   ",
            ),
        )
        assertFalse(
            ActiveSpeakerPolicy.shouldAutoClaimOnEmptySnapshot(
                autoPlayAudio = true,
                activeSpeakerDeviceId = "device-other",
            ),
        )
        assertFalse(
            ActiveSpeakerPolicy.shouldAutoClaimOnEmptySnapshot(
                autoPlayAudio = false,
                activeSpeakerDeviceId = "",
            ),
        )
    }

    @Test
    fun shouldClaimOnManualPttWhenAutoPlayEnabledAndNotActiveSpeaker() {
        assertTrue(
            ActiveSpeakerPolicy.shouldClaimOnManualPtt(
                autoPlayAudio = true,
                isActiveSpeaker = false,
            ),
        )
        assertFalse(
            ActiveSpeakerPolicy.shouldClaimOnManualPtt(
                autoPlayAudio = true,
                isActiveSpeaker = true,
            ),
        )
        assertFalse(
            ActiveSpeakerPolicy.shouldClaimOnManualPtt(
                autoPlayAudio = false,
                isActiveSpeaker = false,
            ),
        )
    }

    @Test
    fun shouldClaimOnServiceStartNeverStealsInBackgroundOrForUnrelatedSettings() {
        // Background ACTION_START never claims.
        assertFalse(
            ActiveSpeakerPolicy.shouldClaimOnServiceStart(
                autoPlayAudio = true,
                isAppInForeground = false,
                isActiveSpeaker = false,
                explicitAutoPlayEnabled = true,
                isStartAction = true,
                lastKnownActiveSpeakerId = "",
            ),
        )
        // Foreground toggle of unrelated setting (bubble/VAD) never steals from another active speaker.
        assertFalse(
            ActiveSpeakerPolicy.shouldClaimOnServiceStart(
                autoPlayAudio = true,
                isAppInForeground = true,
                isActiveSpeaker = false,
                explicitAutoPlayEnabled = false,
                isStartAction = false,
                lastKnownActiveSpeakerId = "device-other",
            ),
        )
        // Foreground ACTION_START when another device is already active speaker does not steal.
        assertFalse(
            ActiveSpeakerPolicy.shouldClaimOnServiceStart(
                autoPlayAudio = true,
                isAppInForeground = true,
                isActiveSpeaker = false,
                explicitAutoPlayEnabled = false,
                isStartAction = true,
                lastKnownActiveSpeakerId = "device-other",
            ),
        )
        // Foreground ACTION_START with no active speaker on server claims cleanly.
        assertTrue(
            ActiveSpeakerPolicy.shouldClaimOnServiceStart(
                autoPlayAudio = true,
                isAppInForeground = true,
                isActiveSpeaker = false,
                explicitAutoPlayEnabled = false,
                isStartAction = true,
                lastKnownActiveSpeakerId = "",
            ),
        )
        // Explicitly toggling autoPlayAudio ON while foregrounded claims active speaker.
        assertTrue(
            ActiveSpeakerPolicy.shouldClaimOnServiceStart(
                autoPlayAudio = true,
                isAppInForeground = true,
                isActiveSpeaker = false,
                explicitAutoPlayEnabled = true,
                isStartAction = true,
                lastKnownActiveSpeakerId = "device-other",
            ),
        )
    }
}
