package dev.voxloop.android

/**
 * Pure Kotlin policy deciding when this Android device should play incoming TTS,
 * show floating reply popovers, or claim active-speaker status on the server.
 */
object ActiveSpeakerPolicy {

    fun shouldPlayIncomingAudio(
        autoPlayAudio: Boolean,
        dndEnabled: Boolean,
        isActiveSpeaker: Boolean,
    ): Boolean {
        return autoPlayAudio && !dndEnabled && isActiveSpeaker
    }

    fun shouldShowReplyPopover(
        dndEnabled: Boolean,
        isActiveSpeaker: Boolean,
    ): Boolean {
        return isActiveSpeaker && !dndEnabled
    }

    fun shouldAutoClaimOnConnect(
        autoPlayAudio: Boolean,
        isAppInForeground: Boolean,
    ): Boolean {
        return autoPlayAudio && isAppInForeground
    }

    fun shouldAutoClaimOnEmptySnapshot(
        autoPlayAudio: Boolean,
        activeSpeakerDeviceId: String,
    ): Boolean {
        return autoPlayAudio && activeSpeakerDeviceId.isBlank()
    }

    fun shouldClaimOnManualPtt(
        autoPlayAudio: Boolean,
        isActiveSpeaker: Boolean,
    ): Boolean {
        return autoPlayAudio && !isActiveSpeaker
    }

    fun shouldClaimOnServiceStart(
        autoPlayAudio: Boolean,
        isAppInForeground: Boolean,
        isActiveSpeaker: Boolean,
        explicitAutoPlayEnabled: Boolean,
        isStartAction: Boolean,
        lastKnownActiveSpeakerId: String,
    ): Boolean {
        if (isActiveSpeaker) return false
        if (!shouldAutoClaimOnConnect(autoPlayAudio, isAppInForeground)) return false
        if (explicitAutoPlayEnabled) return true
        return isStartAction && shouldAutoClaimOnEmptySnapshot(autoPlayAudio, lastKnownActiveSpeakerId)
    }
}
